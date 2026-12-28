//! The tiles kept in memory around the rider (spec §4.5, §14 Phase 10
//! B2: the memory budget of the browser app). Tiles within
//! [`Residency::fetch_radius`] of the rider's tile are fetched; tiles
//! beyond [`Residency::keep_radius`] are dropped (they stay in the chunk
//! cache), and while the decoded tiles exceed [`Residency::budget_bytes`]
//! the farthest ones beyond the fetch radius go too. The renderer streams
//! its meshes from the resident tiles (`ocw-render`: 5 × 5 around the
//! rider), so the fetch radius must cover its radius plus one.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ocw_world::manifest::FileEntry;
use ocw_world::package::{StreamedPackage, Tile, TileKey, WorldPackage};

use super::plan::{tile_chunks, tiles_around};

/// A tile's decoded size before any is resident (for the budget's first
/// plan): about a settled 1 km tile's heights and roads.
pub const EST_TILE_BYTES: u64 = 150 << 10;

/// Which tiles stay in memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Residency {
    /// Tiles up to this ring around the rider's tile are fetched.
    pub fetch_radius: i32,
    /// Tiles beyond this ring are dropped.
    pub keep_radius: i32,
    /// Decoded tiles over this many bytes: the farthest beyond the fetch
    /// radius are dropped (the fetch ring itself is always kept).
    pub budget_bytes: u64,
}

impl Default for Residency {
    fn default() -> Self {
        Self {
            // The renderer meshes 5 × 5 (radius 2) and keeps radius 3.
            fetch_radius: 3,
            keep_radius: 5,
            budget_bytes: 96 << 20,
        }
    }
}

/// What to change around a position.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResidencyPlan {
    /// Tiles to fetch, nearest first.
    pub fetch: Vec<TileKey>,
    /// Tiles to drop.
    pub drop: Vec<TileKey>,
}

impl Residency {
    /// The plan at `centre` for `available` tiles, of which `resident`
    /// (with their sizes in bytes) are loaded and `pending` are on their
    /// way.
    pub fn plan<V>(
        &self,
        available: &BTreeMap<TileKey, V>,
        resident: &BTreeMap<TileKey, u64>,
        pending: &BTreeSet<TileKey>,
        centre: TileKey,
    ) -> ResidencyPlan {
        let fetch = tiles_around(available, centre, self.fetch_radius)
            .into_iter()
            .filter(|k| !resident.contains_key(k) && !pending.contains(k))
            .collect();
        let mut drop: Vec<TileKey> = resident
            .keys()
            .filter(|k| k.ring(centre) > self.keep_radius)
            .copied()
            .collect();
        let mut total: u64 = resident
            .iter()
            .filter(|(k, _)| !drop.contains(k))
            .map(|(_, b)| b)
            .sum();
        if total > self.budget_bytes {
            let mut far: Vec<(&TileKey, &u64)> = resident
                .iter()
                .filter(|(k, _)| k.ring(centre) > self.fetch_radius && !drop.contains(k))
                .collect();
            // Farthest first (then by key, for a stable order).
            far.sort_by_key(|(k, _)| {
                let (dx, dz) = (k.x - centre.x, k.z - centre.z);
                (std::cmp::Reverse(dx * dx + dz * dz), **k)
            });
            for (k, b) in far {
                if total <= self.budget_bytes {
                    break;
                }
                total -= b;
                drop.push(*k);
            }
        }
        ResidencyPlan { fetch, drop }
    }

    /// The plan at `centre` with the tiles `ahead` (spec 4.7.4 *Prefetch*,
    /// S-1: the corridor of the road ahead, nearest along the road first;
    /// [`super::schedule`]): the fetch ring first, then the tiles ahead in
    /// their order; a resident tile ahead is kept also beyond the keep
    /// radius. The budget holds the fetch ring always, then the tiles
    /// ahead in their order while they fit (a tile not resident counted at
    /// the resident tiles' mean size, `est_bytes` while none is), then the
    /// other resident tiles within the keep radius, nearest first; what
    /// does not fit is dropped (or not asked for) – never the fetch ring.
    pub fn plan_ahead<V>(
        &self,
        available: &BTreeMap<TileKey, V>,
        resident: &BTreeMap<TileKey, u64>,
        pending: &BTreeSet<TileKey>,
        centre: TileKey,
        ahead: &[TileKey],
        est_bytes: u64,
    ) -> ResidencyPlan {
        let near = tiles_around(available, centre, self.fetch_radius);
        let near_set: BTreeSet<TileKey> = near.iter().copied().collect();
        let mut seen = near_set.clone();
        let ahead: Vec<TileKey> = ahead
            .iter()
            .copied()
            .filter(|k| available.contains_key(k) && seen.insert(*k))
            .collect();
        let wanted: BTreeSet<TileKey> = seen;
        let mean = if resident.is_empty() {
            est_bytes.max(1)
        } else {
            (resident.values().sum::<u64>() / resident.len() as u64).max(1)
        };
        let size_of = |k: &TileKey| resident.get(k).copied().unwrap_or(mean);
        // Not wanted and beyond the keep radius: dropped at once.
        let mut drop: Vec<TileKey> = resident
            .keys()
            .filter(|k| !wanted.contains(k) && k.ring(centre) > self.keep_radius)
            .copied()
            .collect();
        // The fetch ring always.
        let mut fetch: Vec<TileKey> = near
            .iter()
            .filter(|k| !resident.contains_key(k) && !pending.contains(k))
            .copied()
            .collect();
        let mut used: u64 = near.iter().map(size_of).sum();
        // The tiles ahead in their order while they fit; the resident ones
        // beyond that go.
        let mut cut = ahead.len();
        for (i, k) in ahead.iter().enumerate() {
            let c = size_of(k);
            if used + c > self.budget_bytes {
                cut = i;
                break;
            }
            used += c;
            if !resident.contains_key(k) && !pending.contains(k) {
                fetch.push(*k);
            }
        }
        drop.extend(ahead[cut..].iter().filter(|k| resident.contains_key(k)));
        // The rest within the keep radius while it fits, nearest first
        // (dropped farthest first).
        let d2 = |k: &TileKey| {
            let (dx, dz) = (k.x - centre.x, k.z - centre.z);
            dx * dx + dz * dz
        };
        let mut spare: Vec<(&TileKey, &u64)> = resident
            .iter()
            .filter(|(k, _)| !wanted.contains(k) && k.ring(centre) <= self.keep_radius)
            .collect();
        spare.sort_by_key(|(k, _)| (d2(k), **k));
        let mut spare_drop: Vec<TileKey> = Vec::new();
        for (k, b) in spare {
            if used + b <= self.budget_bytes {
                used += b;
            } else {
                spare_drop.push(*k);
            }
        }
        spare_drop.sort_by_key(|k| (std::cmp::Reverse(d2(k)), *k));
        drop.extend(spare_drop);
        debug_assert!(drop.iter().all(|k| !near_set.contains(k)));
        ResidencyPlan { fetch, drop }
    }
}

/// A streamed package's resident tiles.
#[derive(Debug, Clone)]
pub struct ResidentTiles {
    package: StreamedPackage,
    /// Chunk index of every tile of the package.
    chunks: BTreeMap<TileKey, usize>,
    tiles: BTreeMap<TileKey, Tile>,
    sizes: BTreeMap<TileKey, u64>,
    pending: BTreeSet<TileKey>,
    /// The orthophoto corridor's header and the resident tiles' parts of
    /// it (spec 4.7.4 S-1: the desktop reads them from the package file).
    ortho_head: Option<ocw_world::ortho::OrthoCorridor>,
    ortho: BTreeMap<TileKey, ocw_world::ortho::OrthoTile>,
    pub policy: Residency,
    peak_bytes: u64,
    /// Tiles came or went since the last [`ResidentTiles::take_package`].
    dirty: bool,
    /// The tiles and orthophotos of the last
    /// [`ResidentTiles::take_package_within`] (`None`: none yet).
    within_last: Option<(Vec<TileKey>, Vec<TileKey>)>,
    /// Last query since an arrival, eviction or base change. An unchanged
    /// view can be checked every frame without building two key lists.
    within_checked: Option<(TileKey, i32)>,
    /// The streamed package changed since then ([`ResidentTiles::streamed_mut`]).
    package_changed: bool,
    pub loaded_total: u64,
    pub dropped_total: u64,
}

impl ResidentTiles {
    pub fn new(package: StreamedPackage, file: &FileEntry, policy: Residency) -> Self {
        Self {
            package,
            chunks: tile_chunks(file),
            tiles: BTreeMap::new(),
            sizes: BTreeMap::new(),
            pending: BTreeSet::new(),
            ortho_head: None,
            ortho: BTreeMap::new(),
            policy,
            peak_bytes: 0,
            dirty: true,
            within_last: None,
            within_checked: None,
            package_changed: false,
            loaded_total: 0,
            dropped_total: 0,
        }
    }

    pub fn streamed(&self) -> &StreamedPackage {
        &self.package
    }

    /// The streamed package to change (a lean grid ride's next graph
    /// blocks, spec 4.7.4 *The browser's lean grid ride*): the next
    /// [`ResidentTiles::take_package`] has the change.
    pub fn streamed_mut(&mut self) -> &mut StreamedPackage {
        self.tiles_changed();
        self.package_changed = true;
        &mut self.package
    }

    fn tiles_changed(&mut self) {
        self.dirty = true;
        self.within_checked = None;
    }

    /// The tile under `p` (package metres).
    pub fn tile_at(&self, p: [f64; 2]) -> TileKey {
        TileKey::containing(p, f64::from(self.package.head.tile_size_m))
    }

    /// Plans around `p`: drops what is too far (at once) and returns the
    /// tiles to fetch with their chunk indices, now marked pending.
    pub fn update(&mut self, p: [f64; 2]) -> Vec<(TileKey, usize)> {
        let plan = self
            .policy
            .plan(&self.chunks, &self.sizes, &self.pending, self.tile_at(p));
        for k in &plan.drop {
            self.tiles.remove(k);
            self.sizes.remove(k);
            self.ortho.remove(k);
            self.package.drop_tile_details(*k);
            self.dropped_total += 1;
            self.tiles_changed();
        }
        plan.fetch
            .into_iter()
            .map(|k| {
                self.pending.insert(k);
                (k, self.chunks[&k])
            })
            .collect()
    }

    /// Plans around `p` with the tiles `ahead` (spec 4.7.4 S-1,
    /// [`Residency::plan_ahead`]): drops what is not wanted (at once) and
    /// returns the tiles to fetch with their chunk indices, now marked
    /// pending.
    pub fn update_ahead(&mut self, p: [f64; 2], ahead: &[TileKey]) -> Vec<(TileKey, usize)> {
        let plan = self.policy.plan_ahead(
            &self.chunks,
            &self.sizes,
            &self.pending,
            self.tile_at(p),
            ahead,
            EST_TILE_BYTES,
        );
        for k in &plan.drop {
            self.tiles.remove(k);
            self.sizes.remove(k);
            self.ortho.remove(k);
            self.package.drop_tile_details(*k);
            self.dropped_total += 1;
            self.tiles_changed();
        }
        plan.fetch
            .into_iter()
            .map(|k| {
                self.pending.insert(k);
                (k, self.chunks[&k])
            })
            .collect()
    }

    /// The package's tiles within `reach_m` of `p` that are neither here
    /// nor on their way.
    pub fn lacking_near(&self, p: [f64; 2], reach_m: f64) -> Vec<TileKey> {
        let size = f64::from(self.package.head.tile_size_m);
        let ring = (reach_m / size).ceil() as i32;
        tiles_around(&self.chunks, self.tile_at(p), ring)
            .into_iter()
            .filter(|k| !self.tiles.contains_key(k) && !self.pending.contains(k))
            .filter(|k| super::schedule::box_distance(*k, size, p) <= reach_m)
            .collect()
    }

    /// Asks for `keys` again (now pending): the tiles with their chunks.
    pub fn ask(&mut self, keys: &[TileKey]) -> Vec<(TileKey, usize)> {
        keys.iter()
            .filter_map(|k| self.chunks.get(k).map(|c| (*k, *c)))
            .filter(|(k, _)| self.pending.insert(*k))
            .collect()
    }

    /// Forgets the pending tiles the rider left behind: beyond the keep
    /// radius of `p` and not `ahead` (a fast unicorn flight or a jump
    /// left 120 – 147 tiles queued in the user's log of 2026-12-14, the
    /// page busy fetching tiles it dropped at once). Returns them, so
    /// the caller takes those not yet fetched out of its queue; one
    /// already on its way is dropped when it comes.
    pub fn forget_left_behind(&mut self, p: [f64; 2], ahead: &[TileKey]) -> Vec<TileKey> {
        let centre = self.tile_at(p);
        let keep = self.policy.keep_radius;
        let gone: Vec<TileKey> = self
            .pending
            .iter()
            .filter(|k| k.ring(centre) > keep && !ahead.contains(k))
            .copied()
            .collect();
        for k in &gone {
            self.pending.remove(k);
        }
        gone
    }

    /// The orthophoto corridor's header (its tiles come with
    /// [`ResidentTiles::arrive_ortho`]).
    pub fn set_ortho_head(&mut self, head: Option<ocw_world::ortho::OrthoCorridor>) {
        if self.ortho_head != head {
            self.tiles_changed();
            self.package_changed = true;
        }
        self.ortho_head = head;
    }

    /// A resident (or pending) tile's part of the orthophoto corridor;
    /// dropped with its tile.
    pub fn arrive_ortho(&mut self, key: TileKey, tile: ocw_world::ortho::OrthoTile) {
        if self.tiles.contains_key(&key) || self.pending.contains(&key) {
            self.ortho.insert(key, tile);
            self.tiles_changed();
            // Replacement imagery keeps its key.
            if let Some((_, keys)) = &self.within_last {
                self.package_changed |= keys.binary_search(&key).is_ok();
            }
        }
    }

    /// The tiles that are resident.
    pub fn keys(&self) -> impl Iterator<Item = TileKey> + '_ {
        self.tiles.keys().copied()
    }

    /// Every tile of the package (from the manifest's chunks).
    pub fn all_keys(&self) -> impl Iterator<Item = TileKey> + '_ {
        self.chunks.keys().copied()
    }

    /// Whether the index lists this tile, even when it is not resident.
    pub fn lists_tile(&self, key: TileKey) -> bool {
        self.chunks.contains_key(&key)
    }

    /// The package with the resident tiles within `ring` of the tile under
    /// `p` (and their orthophotos), if those tiles came or went (or the
    /// streamed package changed): what the renderer and the ride get
    /// (spec 4.7.4 S-1 – the tiles further ahead stay decoded here until
    /// the rider comes near). Tiles arriving for the road far ahead do not
    /// make a new package: each one is a copy of every near tile and a
    /// new world set for the renderer (on the Black Forest north grid the
    /// desktop made one every second while the corridor ahead streamed
    /// in, 2026-12-15).
    pub fn take_package_within(&mut self, p: [f64; 2], ring: i32) -> Option<WorldPackage> {
        self.select_within(p, ring).then(|| self.selected_package())
    }

    /// Like [`Self::take_package_within`], but only pick the keys here.
    /// Run the returned job once to copy the selected tiles and their
    /// details off the frame. The job shares this exact revision until it
    /// finishes. Leave arrivals queued meanwhile to avoid copying the
    /// whole resident set on write.
    pub fn take_package_job(
        resident: &mut Arc<Self>,
        p: [f64; 2],
        ring: i32,
    ) -> Option<impl FnOnce() -> WorldPackage + use<>> {
        let r = Arc::get_mut(resident)?;
        r.select_within(p, ring).then(|| {
            let snapshot = Arc::clone(resident);
            move || snapshot.selected_package()
        })
    }

    fn select_within(&mut self, p: [f64; 2], ring: i32) -> bool {
        let c = self.tile_at(p);
        if self.within_checked == Some((c, ring)) {
            return false;
        }
        self.within_checked = Some((c, ring));
        let near = |k: &TileKey| k.ring(c) <= ring;
        let now = (
            self.tiles
                .keys()
                .filter(|k| near(k))
                .copied()
                .collect::<Vec<_>>(),
            self.ortho
                .keys()
                .filter(|k| near(k))
                .copied()
                .collect::<Vec<_>>(),
        );
        if !std::mem::take(&mut self.package_changed) && self.within_last.as_ref() == Some(&now) {
            return false;
        }
        self.within_last = Some(now);
        self.dirty = false;
        true
    }

    fn selected_package(&self) -> WorldPackage {
        let (tiles, ortho) = self.within_last.as_ref().expect("selected resident view");
        self.package.package_with_ortho(
            tiles.iter().map(|k| self.tiles[k].clone()),
            self.ortho_head.as_ref(),
            ortho.iter().map(|k| (*k, self.ortho[k].clone())),
        )
    }

    /// A fetched (verified) tile chunk: decoded and kept, unless the
    /// rider moved on so far that it would be dropped at once. A chunk
    /// with the tile's details (a grid zone's, spec 4.7.4 Q11 (a)) adds
    /// them to the package until the tile is dropped.
    pub fn arrive(&mut self, key: TileKey, bytes: &[u8]) -> Result<(), String> {
        self.pending.remove(&key);
        let tile = self.package.arrive_tile(bytes)?;
        if tile.key != key {
            if !self.tiles.contains_key(&tile.key) {
                self.package.drop_tile_details(tile.key);
            }
            return Err(format!(
                "tile chunk {},{} holds tile {},{}",
                key.x, key.z, tile.key.x, tile.key.z
            ));
        }
        let water = self
            .package
            .base()
            .look
            .water_detail
            .get(&key)
            .map_or(0, |d| d.resident_bytes());
        self.sizes.insert(key, tile.approx_bytes() + water);
        self.tiles.insert(key, tile);
        self.loaded_total += 1;
        self.tiles_changed();
        if let Some((keys, _)) = &self.within_last {
            self.package_changed |= keys.binary_search(&key).is_ok();
        }
        self.peak_bytes = self.peak_bytes.max(self.resident_bytes());
        Ok(())
    }

    /// A tile that could not be fetched (it may be asked for again).
    pub fn failed(&mut self, key: TileKey) {
        self.pending.remove(&key);
        if self.ortho.remove(&key).is_some() {
            self.tiles_changed();
        }
    }

    /// Whether the package has tile `key` (here or not).
    pub fn has_tile(&self, key: TileKey) -> bool {
        self.chunks.contains_key(&key)
    }

    pub fn is_resident(&self, key: TileKey) -> bool {
        self.tiles.contains_key(&key)
    }

    pub fn pending(&self) -> usize {
        self.pending.len()
    }

    pub fn len(&self) -> usize {
        self.tiles.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tiles.is_empty()
    }

    /// Bytes of the decoded resident tiles.
    pub fn resident_bytes(&self) -> u64 {
        self.sizes.values().sum()
    }

    pub fn peak_bytes(&self) -> u64 {
        self.peak_bytes
    }

    /// The tiles of the package (resident or not).
    pub fn tile_count(&self) -> usize {
        self.chunks.len()
    }

    /// All tiles up to `radius` around `p` are resident (the start of a
    /// ride waits for them).
    pub fn ready_around(&self, p: [f64; 2], radius: i32) -> bool {
        tiles_around(&self.chunks, self.tile_at(p), radius)
            .iter()
            .all(|k| self.tiles.contains_key(k))
    }

    /// The package with the resident tiles, if they changed.
    pub fn take_package(&mut self) -> Option<WorldPackage> {
        if !std::mem::take(&mut self.dirty) {
            return None;
        }
        Some(self.package.package_with_ortho(
            self.tiles.values().cloned(),
            self.ortho_head.as_ref(),
            self.ortho.iter().map(|(k, t)| (*k, t.clone())),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream::load::tests::published;
    use crate::stream::plan::base_chunks;

    fn key(x: i32, z: i32) -> TileKey {
        TileKey { x, z }
    }

    #[test]
    fn the_plan_fetches_the_ring_and_drops_beyond_the_keep_radius() {
        let available: BTreeMap<TileKey, ()> = (-6..=6)
            .flat_map(|x| (-6..=6).map(move |z| (key(x, z), ())))
            .collect();
        let policy = Residency {
            fetch_radius: 1,
            keep_radius: 2,
            budget_bytes: u64::MAX,
        };
        let empty = BTreeMap::new();
        let p = policy.plan(&available, &empty, &BTreeSet::new(), key(0, 0));
        assert_eq!(p.fetch.len(), 9);
        assert_eq!(p.fetch[0], key(0, 0));
        assert!(p.drop.is_empty());
        // Moved three tiles east: the columns beyond ring 2 go, the
        // new ring comes; pending tiles are not asked for twice.
        let resident: BTreeMap<TileKey, u64> = p.fetch.iter().map(|k| (*k, 100)).collect();
        let pending: BTreeSet<TileKey> = [key(3, 0)].into();
        let p = policy.plan(&available, &resident, &pending, key(3, 0));
        assert_eq!(p.fetch.len(), 8, "{p:?}");
        assert!(!p.fetch.contains(&key(3, 0)));
        let mut dropped = p.drop.clone();
        dropped.sort();
        assert_eq!(
            dropped,
            [
                key(-1, -1),
                key(-1, 0),
                key(-1, 1),
                key(0, -1),
                key(0, 0),
                key(0, 1)
            ]
        );
    }

    /// Memory budget eviction: over the budget, the farthest tiles beyond
    /// the fetch ring go first; the fetch ring stays even over budget.
    #[test]
    fn the_memory_budget_drops_the_farthest_tiles() {
        let available: BTreeMap<TileKey, ()> = (-4..=4)
            .flat_map(|x| (-4..=4).map(move |z| (key(x, z), ())))
            .collect();
        let resident: BTreeMap<TileKey, u64> = available.keys().map(|k| (*k, 10)).collect();
        let policy = Residency {
            fetch_radius: 1,
            keep_radius: 4,
            budget_bytes: 300,
        };
        let p = policy.plan(&available, &resident, &BTreeSet::new(), key(0, 0));
        // 81 tiles of 10 bytes, 300 allowed: 51 go, the farthest first
        // (all 4 corners of ring 4 among them), never ring ≤ 1.
        assert_eq!(p.drop.len(), 51);
        for c in [key(4, 4), key(-4, 4), key(4, -4), key(-4, -4)] {
            assert!(p.drop.contains(&c));
        }
        assert!(p.drop.iter().all(|k| k.ring(key(0, 0)) > 1));
        // A budget below the fetch ring: only what is beyond it goes.
        let tiny = Residency {
            budget_bytes: 1,
            ..policy
        };
        let p = tiny.plan(&available, &resident, &BTreeSet::new(), key(0, 0));
        assert_eq!(p.drop.len(), 81 - 9);
    }

    fn grid(r: i32) -> BTreeMap<TileKey, ()> {
        (-r..=r)
            .flat_map(|x| (-r..=r).map(move |z| (key(x, z), ())))
            .collect()
    }

    /// Spec 4.7.4 S-1, a position: everything within 3 km (the 7 × 7
    /// tiles of the fetch ring, nearest first); after a move, what is
    /// beyond the keep radius (5) goes, what is within it stays.
    #[test]
    fn the_scheduler_loads_three_km_around_the_rider_and_keeps_five() {
        let available = grid(20);
        let policy = Residency {
            fetch_radius: 3,
            keep_radius: 5,
            budget_bytes: u64::MAX,
        };
        let none = BTreeSet::new();
        let p = policy.plan_ahead(&available, &BTreeMap::new(), &none, key(0, 0), &[], 1);
        assert_eq!(p.fetch.len(), 49);
        assert_eq!(p.fetch[0], key(0, 0));
        assert!(p.fetch.iter().all(|k| k.ring(key(0, 0)) <= 3));
        let resident: BTreeMap<TileKey, u64> = p.fetch.iter().map(|k| (*k, 10)).collect();
        // 4 km east: ring 3 around (4,0) – columns 1 … 7; the old columns
        // −3 … 0 are within 5 of (4,0) only from −1 on.
        let p = policy.plan_ahead(&available, &resident, &none, key(4, 0), &[], 1);
        let mut dropped = p.drop.clone();
        dropped.sort();
        let want: Vec<TileKey> = (-3..=3)
            .flat_map(|z| [key(-3, z), key(-2, z)])
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        assert_eq!(dropped, want);
        assert_eq!(p.fetch.len(), 4 * 7, "columns 4 … 7 come");
    }

    /// Spec 4.7.4 S-1, a route: after the fetch ring the corridor ahead in
    /// riding order; a tile ahead stays beyond the keep radius, the road
    /// behind goes.
    #[test]
    fn the_scheduler_loads_the_route_ahead_and_keeps_it() {
        let available = grid(30);
        let policy = Residency {
            fetch_radius: 1,
            keep_radius: 2,
            budget_bytes: u64::MAX,
        };
        let ahead: Vec<TileKey> = (0..=12).map(|x| key(x, 0)).collect();
        let none = BTreeSet::new();
        let p = policy.plan_ahead(&available, &BTreeMap::new(), &none, key(0, 0), &ahead, 1);
        assert_eq!(p.fetch.len(), 9 + 11, "the ring, then (2,0) … (12,0)");
        assert!(p.fetch[..9].iter().all(|k| k.ring(key(0, 0)) <= 1));
        assert_eq!(p.fetch[9], key(2, 0));
        assert_eq!(*p.fetch.last().unwrap(), key(12, 0));
        // Resident; the rider rode to (3,0): (12,0) is 9 rings ahead and
        // stays; the tiles behind beyond ring 2 go.
        let resident: BTreeMap<TileKey, u64> = p.fetch.iter().map(|k| (*k, 10)).collect();
        let ahead: Vec<TileKey> = (3..=15).map(|x| key(x, 0)).collect();
        let p = policy.plan_ahead(&available, &resident, &none, key(3, 0), &ahead, 1);
        assert!(!p.drop.contains(&key(12, 0)));
        assert!(p.drop.contains(&key(0, 0)) && p.drop.contains(&key(-1, 1)));
        assert!(!p.drop.contains(&key(1, 0)), "within the keep radius");
        assert_eq!(
            &p.fetch[p.fetch.len() - 3..],
            [key(13, 0), key(14, 0), key(15, 0)]
        );
    }

    /// Spec 4.7.4 S-1, a junction fan: both exits of the Y ahead are
    /// loaded, the road behind is not.
    #[test]
    fn the_scheduler_loads_every_exit_of_the_junction_ahead() {
        use crate::stream::schedule::{CORRIDOR_M, STEP_M, corridor_tiles, junction_fan};
        let net = crate::stream::schedule::tests::y_junction();
        let pts = junction_fan(&net, 0, 1000.0, true, 8000.0, STEP_M);
        let ahead = corridor_tiles(&pts, CORRIDOR_M, 1000.0);
        let available = grid(15);
        let policy = Residency::default();
        let p = policy.plan_ahead(
            &available,
            &BTreeMap::new(),
            &BTreeSet::new(),
            key(1, 0),
            &ahead,
            1,
        );
        let f: BTreeSet<TileKey> = p.fetch.iter().copied().collect();
        // North-east and south-east, 5 km beyond the junction.
        assert!(f.contains(&key(7, -5)) && f.contains(&key(7, 4)));
        // Behind: only the fetch ring reaches west (x ≥ −2).
        assert!(f.iter().all(|k| k.x >= -2));
        assert!(!f.contains(&key(-3, 0)));
    }

    /// Spec 4.7.4 S-1, the memory budget: the tiles ahead are asked for
    /// only while they fit; over the budget the spare tiles go first,
    /// then the farthest ahead – never the fetch ring.
    #[test]
    fn the_scheduler_keeps_to_the_memory_budget() {
        let available = grid(30);
        let policy = Residency {
            fetch_radius: 1,
            keep_radius: 3,
            budget_bytes: 150,
        };
        let ahead: Vec<TileKey> = (2..=20).map(|x| key(x, 0)).collect();
        let none = BTreeSet::new();
        let p = policy.plan_ahead(&available, &BTreeMap::new(), &none, key(0, 0), &ahead, 10);
        // 9 ring tiles (90) and 6 ahead (60) fit 150.
        assert_eq!(p.fetch.len(), 15);
        assert_eq!(*p.fetch.last().unwrap(), key(7, 0));
        // Over the budget: spare tiles (within the keep radius but not
        // wanted) first, the farthest first, then the far end ahead.
        let mut resident: BTreeMap<TileKey, u64> = p.fetch.iter().map(|k| (*k, 10)).collect();
        resident.insert(key(-3, 3), 10);
        resident.insert(key(-1, 2), 10);
        let p = policy.plan_ahead(&available, &resident, &none, key(0, 0), &ahead, 10);
        assert_eq!(p.drop.len(), 2);
        assert_eq!(p.drop[0], key(-3, 3), "the farthest spare one first");
        assert!(p.fetch.is_empty());
        // A budget below the ring: the ring stays, everything else goes.
        let tiny = Residency {
            budget_bytes: 1,
            ..policy
        };
        let p = tiny.plan_ahead(&available, &resident, &none, key(0, 0), &ahead, 10);
        assert!(p.drop.iter().all(|k| k.ring(key(0, 0)) > 1));
        assert_eq!(p.drop.len(), resident.len() - 9);
    }

    #[test]
    fn resident_tiles_follow_the_rider() {
        let (bytes, m) = published();
        let file = m.package_file().unwrap();
        let base: Vec<u8> = base_chunks(file)[1..]
            .iter()
            .flat_map(|&i| {
                let c = &file.chunks[i];
                bytes[c.offset as usize..(c.offset + c.size) as usize].to_vec()
            })
            .collect();
        let header = &bytes[..file.chunks[0].size as usize];
        let s = StreamedPackage::from_parts(header, &base).unwrap();
        let mut r = ResidentTiles::new(
            s,
            file,
            Residency {
                fetch_radius: 1,
                keep_radius: 1,
                budget_bytes: u64::MAX,
            },
        );
        // The package is 4 × 3 tiles (x 0..3, z 0..2); at tile 0,0.
        let want = r.update([100.0, 100.0]);
        assert_eq!(want.len(), 4);
        assert_eq!(r.pending(), 4);
        assert!(r.lists_tile(key(0, 0)));
        assert!(!r.is_resident(key(0, 0)));
        assert!(!r.lists_tile(key(4, 0)));
        assert!(r.update([100.0, 100.0]).is_empty(), "asked once");
        for (k, i) in &want {
            let c = &file.chunks[*i];
            r.arrive(*k, &bytes[c.offset as usize..(c.offset + c.size) as usize])
                .unwrap();
        }
        assert!(r.ready_around([100.0, 100.0], 1));
        assert_eq!(r.len(), 4);
        let pkg = r.take_package().unwrap();
        assert_eq!(pkg.tiles.len(), 4);
        assert!(r.take_package().is_none(), "unchanged");
        let full = WorldPackage::from_bytes(&bytes).unwrap();
        assert_eq!(pkg.tiles[&key(1, 1)], full.tiles[&key(1, 1)]);
        let peak = r.peak_bytes();
        assert_eq!(peak, r.resident_bytes());
        // Three tiles east: x 0..1 are dropped, x 2..3 come.
        let want = r.update([3100.0, 100.0]);
        assert_eq!(r.len(), 0, "ring 2 and 3 are beyond keep 1");
        assert!(r.take_package().unwrap().tiles.is_empty());
        assert_eq!(want.len(), 4);
        assert_eq!(r.dropped_total, 4);
        assert_eq!(r.peak_bytes(), peak);
        // A chunk that is not the tile it should be is refused.
        let (k, _) = want[0];
        let other = want[1].1;
        let c = &file.chunks[other];
        assert!(
            r.arrive(k, &bytes[c.offset as usize..(c.offset + c.size) as usize])
                .is_err()
        );
        r.failed(k);
        assert_eq!(r.tile_count(), 12);
        // The rider flew on before the rest came: the tiles left behind
        // are no longer pending (the queue does not grow), those ahead
        // stay.
        assert_eq!(r.pending(), 3);
        let gone = r.forget_left_behind([100.0, 100.0], &[want[1].0]);
        assert_eq!(gone.len(), 2, "{gone:?}");
        assert!(!gone.contains(&want[1].0));
        assert_eq!(r.pending(), 1);
        assert!(r.forget_left_behind([3100.0, 100.0], &[]).is_empty());
    }

    /// The desktop's hitch of 2026-12-15 (Black Forest north grid): every
    /// tile that arrived for the road far ahead made a new package of the
    /// near tiles – a copy of them and a new world set once a second. A
    /// package within the ring comes only when the tiles within it change
    /// (or the streamed package does).
    #[test]
    fn far_tiles_arriving_make_no_new_package_of_the_near_ones() {
        let (bytes, m) = published();
        let file = m.package_file().unwrap();
        let base: Vec<u8> = base_chunks(file)[1..]
            .iter()
            .flat_map(|&i| {
                let c = &file.chunks[i];
                bytes[c.offset as usize..(c.offset + c.size) as usize].to_vec()
            })
            .collect();
        let header = &bytes[..file.chunks[0].size as usize];
        let s = StreamedPackage::from_parts(header, &base).unwrap();
        let mut r = ResidentTiles::new(
            s,
            file,
            Residency {
                fetch_radius: 3,
                keep_radius: 3,
                budget_bytes: u64::MAX,
            },
        );
        let chunk = |k: TileKey| {
            let c = &file.chunks[r_chunk(file, k)];
            &bytes[c.offset as usize..(c.offset + c.size) as usize]
        };
        // The package is 4 × 3 tiles (x 0..3, z 0..2); the rider at 0,0,
        // its ring 0 (the tile itself) is what the renderer gets.
        let at = [100.0, 100.0];
        let want = r.update(at);
        assert_eq!(want.len(), 12);
        r.arrive(key(0, 0), chunk(key(0, 0))).unwrap();
        let first = r.take_package_within(at, 0).unwrap();
        assert_eq!(first.tiles.len(), 1);
        assert!(r.take_package_within(at, 0).is_none(), "unchanged");
        // The tiles farther away arrive one by one: no new package.
        for k in [key(1, 0), key(2, 0), key(3, 0), key(3, 2)] {
            r.arrive(k, chunk(k)).unwrap();
            assert!(r.take_package_within(at, 0).is_none(), "{k:?} is not near");
        }
        // The rider moves on to tile 1,0 (resident): a new package.
        let on = [1100.0, 100.0];
        assert_eq!(r.take_package_within(on, 1).unwrap().tiles.len(), 3);
        assert!(r.take_package_within(on, 1).is_none());
        // A near tile comes: a new package with it.
        r.arrive(key(1, 1), chunk(key(1, 1))).unwrap();
        // (0,0), (1,0), (2,0) and (1,1) within ring 1 of 1,0.
        assert_eq!(r.take_package_within(on, 1).unwrap().tiles.len(), 4);
        for _ in 0..120 {
            assert!(r.take_package_within(on, 1).is_none());
        }
        // Same centre, changed view radius. A late photo in the ring
        // (including a replacement with the same key) must reach the view.
        assert_eq!(r.take_package_within(on, 0).unwrap().tiles.len(), 1);
        r.set_ortho_head(Some(Default::default()));
        assert!(r.take_package_within(on, 0).is_some());
        for _ in 0..2 {
            r.arrive_ortho(key(1, 0), Default::default());
            let p = r.take_package_within(on, 0).unwrap();
            assert!(p.look.ortho.unwrap().tiles.contains_key(&key(1, 0)));
            assert!(r.take_package_within(on, 0).is_none());
        }
        // A photo can arrive before a pending tile fails.
        r.arrive_ortho(key(2, 1), Default::default());
        let expected = r.clone().take_package_within(on, 1).unwrap();
        let mut shared = Arc::new(r);
        let job = ResidentTiles::take_package_job(&mut shared, on, 1).unwrap();
        assert!(Arc::get_mut(&mut shared).is_none());
        assert!(ResidentTiles::take_package_job(&mut shared, on, 0).is_none());
        assert_eq!(std::thread::spawn(job).join().unwrap(), expected);
        assert!(ResidentTiles::take_package_job(&mut shared, on, 1).is_none());
        Arc::get_mut(&mut shared).unwrap().failed(key(2, 1));
        let updated = ResidentTiles::take_package_job(&mut shared, on, 1).unwrap()();
        assert_eq!(updated.look.ortho.unwrap().tiles.len(), 1);
        let mut r = Arc::into_inner(shared).unwrap();
        assert!(r.take_package_within(on, 1).is_none());
        r.arrive(key(1, 1), chunk(key(1, 1))).unwrap();
        assert_eq!(r.take_package_within(on, 1).unwrap().tiles.len(), 4);
        // The streamed package changes (a lean ride's next graph blocks).
        let _ = r.streamed_mut();
        assert!(r.take_package_within(on, 1).is_some());
        assert!(r.take_package_within(on, 1).is_none());
    }

    /// The chunk of tile `k` in `file`.
    fn r_chunk(file: &FileEntry, k: TileKey) -> usize {
        tile_chunks(file)[&k]
    }
}
