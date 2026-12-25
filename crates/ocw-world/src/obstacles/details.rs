//! The static obstacles of a streamed grid zone's tiles (spec 4.7.4 Q11
//! (a)): the zone's graph blocks hold only the road network, so the
//! buildings, bridge railings and `OBST` points, lines and tree cells of a
//! tile come with the tile and go with it. Like the streamed street lamps
//! ([`super::StreamedLamps`]) the server's session and the client's
//! prediction share them, each tile they reach has a version, and a cached
//! spatial index of an older version is built again.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, Ordering};

use super::{TileObstacles, TileSource, WorldObstacles, piece_id, resolved_tile};
use crate::package::{TileKey, WorldPackage};

#[derive(Debug, Clone, Default, PartialEq)]
struct Inner {
    /// Per tile reached: per source tile (whose details placed them) what
    /// it adds there (a building or a railing can reach the next tile).
    by_tile: BTreeMap<TileKey, BTreeMap<TileKey, TileSource>>,
    /// Per source tile the tiles it reaches.
    sources: BTreeMap<TileKey, Vec<TileKey>>,
    /// Per source tile which tiles round it had obstacles when it was
    /// placed, and a hash of its points and lines as placed: a gate and its
    /// line can lie in two tiles ([`super::resolved_tile`]).
    seen: BTreeMap<TileKey, (u16, u64)>,
    /// Tree cells per tile side of the streamed tiles (from their `OBST`).
    tree_side: Option<usize>,
    versions: BTreeMap<TileKey, u64>,
    next: u64,
}

/// The streamed tiles' obstacles (see the module); off unless the world
/// is a grid zone whose tiles carry their details.
#[derive(Default)]
pub struct StreamedDetails {
    on: AtomicBool,
    inner: RwLock<Inner>,
}

/// A source tile's number in the obstacle ids (20 bits): its lines and
/// rings are numbered from it, so two tiles' never share an id.
pub(super) fn salt(key: TileKey) -> u64 {
    ((key.x as u32 as u64 & 0x3FF) << 10) | (key.z as u32 as u64 & 0x3FF)
}

impl StreamedDetails {
    fn read(&self) -> std::sync::RwLockReadGuard<'_, Inner> {
        self.inner.read().unwrap_or_else(|e| e.into_inner())
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, Inner> {
        self.inner.write().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn on(&self) -> bool {
        self.on.load(Ordering::Relaxed)
    }

    pub(super) fn set_on(&self, on: bool) {
        self.on.store(on, Ordering::Relaxed);
    }

    /// The sources' additions to tile `key` (by source tile).
    pub(super) fn sources_in(&self, key: TileKey) -> Vec<(TileKey, TileSource)> {
        self.read()
            .by_tile
            .get(&key)
            .map(|m| m.iter().map(|(k, s)| (*k, s.clone())).collect())
            .unwrap_or_default()
    }

    pub(super) fn tree_side(&self) -> Option<usize> {
        self.read().tree_side
    }

    pub(super) fn tiles(&self) -> Vec<TileKey> {
        self.read().by_tile.keys().copied().collect()
    }

    pub(super) fn version(&self, key: TileKey) -> u64 {
        self.read().versions.get(&key).copied().unwrap_or(0)
    }

    pub(super) fn has_source(&self, key: TileKey) -> bool {
        self.read().sources.contains_key(&key)
    }

    pub(super) fn source_tiles(&self) -> Vec<TileKey> {
        self.read().sources.keys().copied().collect()
    }

    /// Sets what source tile `source` adds (`reach`: per tile reached).
    pub(super) fn set(
        &self,
        source: TileKey,
        reach: BTreeMap<TileKey, TileSource>,
        tree_side: Option<usize>,
    ) {
        let mut w = self.write();
        drop_source(&mut w, source);
        if w.tree_side.is_none() {
            w.tree_side = tree_side;
        }
        let keys: Vec<TileKey> = reach.keys().copied().collect();
        for (k, src) in reach {
            w.by_tile.entry(k).or_default().insert(source, src);
            bump(&mut w, k);
        }
        w.sources.insert(source, keys);
    }

    pub(super) fn drop_source(&self, source: TileKey) {
        drop_source(&mut self.write(), source);
    }

    /// Whether source tile `key` was placed with other neighbours than
    /// `round`.
    fn seen_other(&self, key: TileKey, round: u16) -> bool {
        self.read().seen.get(&key).is_some_and(|s| s.0 != round)
    }

    /// Notes the neighbours of source tile `key`; `true` when its points
    /// and lines are those it was placed with.
    fn seen_same(&self, key: TileKey, round: u16, hash: u64) -> bool {
        let mut w = self.write();
        let Some(s) = w.seen.get_mut(&key) else {
            return false;
        };
        s.0 = round;
        s.1 == hash
    }

    fn set_seen(&self, key: TileKey, round: u16, hash: u64) {
        self.write().seen.insert(key, (round, hash));
    }

    pub(super) fn approx_bytes(&self) -> usize {
        let r = self.read();
        r.by_tile
            .values()
            .flat_map(|m| m.values())
            .map(super::source_bytes)
            .sum::<usize>()
            + r.sources.values().map(|v| v.len() * 8 + 48).sum::<usize>()
            + r.versions.len() * 24
    }
}

fn bump(w: &mut Inner, key: TileKey) {
    w.next += 1;
    let v = w.next;
    w.versions.insert(key, v);
}

fn drop_source(w: &mut Inner, source: TileKey) {
    w.seen.remove(&source);
    let Some(reach) = w.sources.remove(&source) else {
        return;
    };
    for k in reach {
        if let Some(m) = w.by_tile.get_mut(&k) {
            m.remove(&source);
            if m.is_empty() {
                w.by_tile.remove(&k);
            }
        }
        bump(w, k);
    }
}

/// A hash of a tile's points and lines.
fn shape_hash(t: &TileObstacles) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for p in &t.points {
        (p.kind, p.flags, p.pos.map(f32::to_bits)).hash(&mut h);
        [p.angle, p.width_m].map(f32::to_bits).hash(&mut h);
    }
    for l in &t.lines {
        (l.kind, l.points.len()).hash(&mut h);
        for p in &l.points {
            p.map(f32::to_bits).hash(&mut h);
        }
    }
    h.finish()
}

/// Which of the 8 tiles round `key` have obstacles in `o` (a bit each).
fn neighbours(o: &super::Obstacles, key: TileKey) -> u16 {
    let mut m = 0;
    for dz in -1..=1 {
        for dx in -1..=1 {
            let k = TileKey {
                x: key.x + dx,
                z: key.z + dz,
            };
            m = m << 1 | u16::from(k != key && o.tiles.contains_key(&k));
        }
    }
    m
}

impl WorldObstacles {
    /// The obstacles of a streamed grid zone's tiles come with the tiles
    /// (spec 4.7.4 Q11 (a), [`WorldObstacles::sync_streamed_details`]):
    /// on for a zone whose graph blocks hold no tile details.
    pub fn with_streamed_details(self, on: bool) -> Self {
        self.details.set_on(on);
        self
    }

    /// [`WorldObstacles::with_streamed_details`] on a shared map (before
    /// its first tiles).
    pub fn set_streamed_details(&self, on: bool) {
        self.details.set_on(on);
    }

    /// Whether the tiles' obstacles come with the streamed tiles.
    pub fn streams_details(&self) -> bool {
        self.details.on()
    }

    /// Brings the streamed tiles' obstacles – buildings, bridge railings,
    /// `OBST` points, lines and tree cells – to the tiles of `pkg` (the
    /// resident package of a grid zone whose tiles carry their details):
    /// those not placed yet are placed from `pkg`'s per-tile parts, those
    /// no longer in it dropped. Returns (placed, dropped) tiles; nothing
    /// when the details are not streamed.
    pub fn sync_streamed_details(&self, pkg: &WorldPackage) -> (usize, usize) {
        if !self.details.on() {
            return (0, 0);
        }
        let wanted: BTreeSet<TileKey> = pkg.tiles.keys().copied().collect();
        let mut dropped = 0;
        for key in self.details.source_tiles() {
            if !wanted.contains(&key) {
                self.details.drop_source(key);
                dropped += 1;
            }
        }
        let mut placed = 0;
        for &key in &wanted {
            // Which tiles round it have obstacles: with another one there a
            // gate at the border may find its line, or a line its gate.
            let round = pkg.obstacles.as_ref().map_or(0, |o| neighbours(o, key));
            let has = self.details.has_source(key);
            if has && !self.details.seen_other(key, round) {
                continue;
            }
            let own = pkg
                .obstacles
                .as_ref()
                .and_then(|o| resolved_tile(o, key))
                .map(|t| t.into_owned());
            let hash = own.as_ref().map_or(0, shape_hash);
            if has && self.details.seen_same(key, round, hash) {
                continue;
            }
            let mut one = WorldPackage::empty_like(pkg);
            one.buildings = pkg
                .buildings
                .as_ref()
                .and_then(|b| b.get(&key))
                .map(|b| BTreeMap::from([(key, b.clone())]));
            one.bridges = pkg
                .bridges
                .as_ref()
                .and_then(|b| b.get(&key))
                .map(|b| BTreeMap::from([(key, b.clone())]));
            one.obstacles = pkg.obstacles.as_ref().map(|o| crate::obstacles::Obstacles {
                tree_side: o.tree_side,
                tiles: own.map(|t| (key, t)).into_iter().collect(),
            });
            let tree_side = pkg.obstacles.as_ref().map(|o| usize::from(o.tree_side));
            let mut w = WorldObstacles::base_with(&one, |o, k| {
                o.tiles.get(&k).map(std::borrow::Cow::Borrowed)
            });
            // Lines and railings numbered from the source tile.
            let s = salt(key);
            for src in w.tiles.values_mut() {
                for p in &mut src.pieces {
                    let kind = p.id >> 56;
                    let line = (p.id >> 20) & 0xFFFF;
                    p.id = piece_id(
                        8 | kind,
                        ((s << 16) | line) as usize,
                        (p.id & 0xFFFFF) as usize,
                    );
                }
            }
            self.details
                .set(key, std::mem::take(&mut w.tiles), tree_side);
            self.details.set_seen(key, round, hash);
            placed += 1;
        }
        (placed, dropped)
    }

    /// The streamed tiles whose obstacles are placed.
    pub fn streamed_detail_tiles(&self) -> Vec<TileKey> {
        self.details.source_tiles()
    }
}

impl Clone for StreamedDetails {
    fn clone(&self) -> Self {
        Self {
            on: AtomicBool::new(self.on()),
            inner: RwLock::new(self.read().clone()),
        }
    }
}

impl PartialEq for StreamedDetails {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
            || (self.on() == other.on() && self.read().by_tile == other.read().by_tile)
    }
}

impl std::fmt::Debug for StreamedDetails {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StreamedDetails")
            .field("on", &self.on())
            .field("sources", &self.read().sources.len())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buildings::{Building, BuildingKind, Roof};
    use crate::obstacles::{LineObstacle, ObstacleKind, Obstacles, PointObstacle, TileObstacles};
    use crate::package::Tile;

    fn tile(key: TileKey) -> Tile {
        Tile {
            key,
            heights: vec![0.0; 4],
            roads: Vec::new(),
        }
    }

    /// Two tiles with a house reaching across their border, a fence across
    /// it and a post, and the tree cells of the first.
    fn package() -> WorldPackage {
        let mut pkg = WorldPackage::empty_like(&crate::obstacles::tests::empty_package());
        pkg.name = "Fictional Streamed".into();
        let (a, b) = (TileKey { x: 0, z: 0 }, TileKey { x: 1, z: 0 });
        pkg.tiles = BTreeMap::from([(a, tile(a)), (b, tile(b))]);
        let house = |x0: f32| Building {
            kind: BuildingKind::House,
            outline: vec![
                [x0, 100.0],
                [x0 + 12.0, 100.0],
                [x0 + 12.0, 110.0],
                [x0, 110.0],
            ],
            holes: vec![],
            base_y: 0.0,
            eave_y: 6.0,
            roof: Roof::Flat,
            tags: Default::default(),
            parts: Default::default(),
        };
        pkg.buildings = Some(BTreeMap::from([
            (a, vec![house(995.0), house(200.0)]),
            (b, vec![house(1500.0)]),
        ]));
        let mut cells = vec![0u8; 125 * 125];
        cells[17] = crate::landuse::LandClass::Forest.code() + 1;
        let mut ta = TileObstacles {
            points: vec![PointObstacle {
                kind: ObstacleKind::Post,
                flags: 0,
                pos: [30.5, 40.25],
                angle: 0.0,
                width_m: 0.0,
                height_m: 7.0,
            }],
            lines: vec![LineObstacle {
                kind: ObstacleKind::Fence,
                flags: 0,
                height_m: 1.2,
                points: vec![[900.0, 500.0], [1100.0, 500.0]],
            }],
            trees: Vec::new(),
        };
        ta.set_tree_cells(&cells);
        pkg.obstacles = Some(Obstacles {
            tree_side: 125,
            tiles: BTreeMap::from([(a, ta)]),
        });
        pkg
    }

    /// What a tile's index holds, without the ids (the streamed tiles
    /// number theirs from their source tile).
    fn shapes(o: &WorldObstacles, key: TileKey) -> Vec<String> {
        let mut v: Vec<String> = o
            .tile_index(key)
            .map(|i| {
                i.solids()
                    .iter()
                    .map(|s| format!("{:?} {:?} {:?}", s.kind, s.shape, s.y))
                    .collect()
            })
            .unwrap_or_default();
        v.sort();
        v
    }

    /// Spec 4.7.4 Q11 (a): the obstacles of a streamed grid zone's tiles
    /// come with the tiles – the same solids as a whole package's – and go
    /// with them; their tiles' versions move, so cached indexes are built
    /// again; the ids stay unique.
    #[test]
    fn the_streamed_tiles_bring_their_obstacles() {
        let pkg = package();
        let whole = WorldObstacles::from_package(&pkg).unwrap();
        let base = WorldPackage::empty_like(&pkg);
        let off = WorldObstacles::from_streamed_base(&base);
        assert_eq!(off.sync_streamed_details(&pkg), (0, 0), "off for packages");
        let o = WorldObstacles::from_streamed_base(&base).with_streamed_details(true);
        assert!(o.streams_details());
        let (a, b) = (TileKey { x: 0, z: 0 }, TileKey { x: 1, z: 0 });
        assert!(o.tile_index(a).is_none());
        let v0 = o.tile_version(b);
        assert_eq!(o.sync_streamed_details(&pkg), (2, 0));
        assert_ne!(o.tile_version(b), v0);
        for k in [a, b] {
            assert_eq!(shapes(&o, k), shapes(&whole, k), "{k:?}");
            let index = o.tile_index(k).unwrap();
            let ids: BTreeSet<u64> = index.solids().iter().map(|s| s.id).collect();
            let segments = index
                .solids()
                .iter()
                .filter(|s| s.kind != ObstacleKind::Tree)
                .count();
            assert!(ids.len() >= segments, "unique ids in {k:?}");
        }
        assert_eq!(o.tile_tree_cells(a), whole.tile_tree_cells(a));
        let mut tiles: Vec<TileKey> = o.tiles().collect();
        tiles.sort();
        let mut want: Vec<TileKey> = whole.tiles().collect();
        want.sort();
        assert_eq!(tiles, want);
        // Tile a went: its house and fence leave tile b too.
        let mut only_b = pkg.clone();
        only_b.tiles.remove(&a);
        let v = o.tile_version(b);
        assert_eq!(o.sync_streamed_details(&only_b), (0, 1));
        assert_ne!(o.tile_version(b), v);
        assert!(o.tile_index(a).is_none());
        let only = WorldObstacles::from_package(&WorldPackage {
            buildings: Some(BTreeMap::from([(
                b,
                pkg.buildings.as_ref().unwrap()[&b].clone(),
            )])),
            ..WorldPackage::empty_like(&pkg)
        })
        .unwrap();
        assert_eq!(shapes(&o, b), shapes(&only, b));
        assert_eq!(o.streamed_detail_tiles(), vec![b]);
    }

    /// No fence in a fence (decision 2026-12-24) across a tile border: the
    /// fence is stored in tile a, its gate stands in tile b. Whatever tile
    /// streams in first, once both are there the line is open and the gate
    /// stands in it, as in the whole package; the cached index is told.
    #[test]
    fn a_gate_and_its_fence_in_two_streamed_tiles() {
        let mut pkg = package();
        let (a, b) = (TileKey { x: 0, z: 0 }, TileKey { x: 1, z: 0 });
        let gate = TileObstacles {
            points: vec![PointObstacle {
                kind: ObstacleKind::Gate,
                flags: 0,
                pos: [1001.0, 500.0],
                angle: 0.3,
                width_m: 0.0,
                height_m: 1.2,
            }],
            ..Default::default()
        };
        pkg.obstacles.as_mut().unwrap().tiles.insert(b, gate);
        let whole = WorldObstacles::from_package(&pkg).unwrap();
        let open = |o: &WorldObstacles| {
            [a, b].iter().all(|k| {
                o.tile_index(*k).is_none_or(|i| {
                    i.solids()
                        .iter()
                        .filter(|s| s.kind == ObstacleKind::Fence)
                        .all(|s| {
                            let (lo, hi) = s.bounds();
                            hi[0] < 999.7 || lo[0] > 1002.3
                        })
                })
            })
        };
        assert!(open(&whole));
        for first in [a, b] {
            let base = WorldPackage::empty_like(&pkg);
            let o = WorldObstacles::from_streamed_base(&base).with_streamed_details(true);
            let one = pkg.cut(&BTreeSet::from([first]));
            assert_eq!(o.sync_streamed_details(&one), (1, 0));
            assert!(!open(&o) || first == b);
            let v = o.tile_version(a) + o.tile_version(b);
            let (placed, dropped) = o.sync_streamed_details(&pkg);
            assert_eq!((placed, dropped), (2, 0), "{first:?}");
            assert!(o.tile_version(a) + o.tile_version(b) > v);
            assert!(open(&o), "{first:?}");
            for k in [a, b] {
                assert_eq!(shapes(&o, k), shapes(&whole, k), "{first:?} {k:?}");
            }
            assert_eq!(o.sync_streamed_details(&pkg), (0, 0));
        }
    }
}
