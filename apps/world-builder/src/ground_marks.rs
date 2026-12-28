//! What of a package's ground, water and tunnels changed since the last
//! look, by tile (spec 4.8.6 *Rule: nothing obstructs the road*): the ground
//! is settled under the drawn roads again and again until nothing is left,
//! and after every step that shapes it, but only where something changed. On
//! Tenerife each of these sweeps took 25 minutes for the whole island
//! (2026-12-27), for a few tunnels' ends.

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use ocw_world::WorldPackage;
use ocw_world::package::TileKey;

/// So near a border (m) a change concerns the tile beyond it too: the ground
/// in front of a portal is cut up to 60 m on.
const BORDER_M: f64 = 65.0;

/// Marks per tile, of all that the settling depends on: of its middle and of
/// the parts within [`BORDER_M`] of its borders, by [`part`].
#[derive(Debug, Clone, Default, PartialEq, Hash)]
pub struct Marks(BTreeMap<TileKey, [u64; 9]>);

/// Which of a tile's 3 x 3 parts grid vertex `i` of `n` by `n` is in, the
/// border parts `edge` vertices wide.
fn part(i: usize, n: usize, edge: usize) -> usize {
    let of = |k: usize| usize::from(k >= edge) + usize::from(k + edge >= n);
    3 * of(i / n) + of(i % n)
}

impl Marks {
    pub fn of(pkg: &WorldPackage) -> Self {
        let size = f64::from(pkg.tile_size_m);
        // The tunnels' sections decide where the ground is cut away.
        let mut cuts: BTreeMap<TileKey, u64> = BTreeMap::new();
        if let (Some(g), Some(t)) = (pkg.graph.as_deref(), pkg.look.tunnels.as_ref()) {
            for e in g.edges.iter().filter(|e| e.tunnel) {
                let Some(l) = t.edges.get(&e.id.0) else {
                    continue;
                };
                let mut h = hasher();
                format!("{l:?}").hash(&mut h);
                let mark = h.finish();
                let tiles: BTreeSet<TileKey> = (e.points.iter())
                    .map(|p| TileKey::containing(*p, size))
                    .collect();
                for k in tiles {
                    let m = cuts.entry(k).or_default();
                    *m = m.rotate_left(7) ^ mark;
                }
            }
        }
        let n = pkg.samples as usize;
        let edge = (BORDER_M / pkg.spacing_m()).ceil() as usize + 1;
        let keys: Vec<TileKey> = pkg.tiles.keys().copied().collect();
        let marks = ocw_worldgen::par::map(&keys, ocw_worldgen::par::threads(), |k| {
            let mut parts: [_; 9] = std::array::from_fn(|_| hasher());
            for (i, y) in pkg.tiles[k].heights.iter().enumerate() {
                y.to_bits().hash(&mut parts[part(i, n, edge)]);
            }
            for (i, l) in (pkg.landuse.iter())
                .filter_map(|l| l.tiles.get(k))
                .flat_map(|t| &t.water)
            {
                (i, l.to_bits()).hash(&mut parts[part(*i as usize, n, edge)]);
            }
            parts.map(|mut h| {
                cuts.get(k).hash(&mut h);
                h.finish()
            })
        });
        Self(keys.into_iter().zip(marks).collect())
    }

    /// (With the program's own mark: another builder may draw the roads
    /// another way.)
    fn digest(&self) -> String {
        let mut h = hasher();
        let exe = std::env::current_exe().and_then(std::fs::metadata);
        (exe.ok().map(|m| (m.len(), m.modified().ok()))).hash(&mut h);
        self.hash(&mut h);
        format!("{:016x}", h.finish())
    }

    /// Notes beside the package at `path` that its ground is settled as
    /// these marks say.
    pub fn note(&self, path: &Path) {
        let _ = std::fs::write(note_of(path), self.digest());
    }

    /// The marks of `pkg`, read from `path`, where the step before noted
    /// its ground as settled just as it is; else none, and all of it is
    /// looked at.
    pub fn noted(path: &Path, pkg: &WorldPackage) -> Self {
        let now = Self::of(pkg);
        let noted = std::fs::read_to_string(note_of(path)).unwrap_or_default();
        if noted == now.digest() {
            now
        } else {
            Self::default()
        }
    }

    /// The tiles of `pkg` whose roads must be looked at again: those changed
    /// since these marks, and the ones beside them where it changed near
    /// their border ([`BORDER_M`]).
    pub fn changed(&self, pkg: &WorldPackage) -> BTreeSet<TileKey> {
        let now = Self::of(pkg);
        let mut out = BTreeSet::new();
        for (k, m) in &now.0 {
            let had = self.0.get(k);
            for (i, m) in m.iter().enumerate() {
                if had.is_some_and(|h| h[i] == *m) {
                    continue;
                }
                // (A corner part concerns the tiles beside it as well.)
                let to = |d: usize| if d == 0 { -1..=0 } else { 0..=d as i32 - 1 };
                for z in to(i / 3) {
                    for x in to(i % 3) {
                        out.insert(TileKey {
                            x: k.x + x,
                            z: k.z + z,
                        });
                    }
                }
            }
        }
        out.retain(|k| now.0.contains_key(k));
        out
    }
}

fn note_of(path: &Path) -> PathBuf {
    let mut p = path.as_os_str().to_owned();
    p.push(".settled");
    p.into()
}

fn hasher() -> std::collections::hash_map::DefaultHasher {
    std::collections::hash_map::DefaultHasher::new()
}
