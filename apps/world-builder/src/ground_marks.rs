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

/// A mark per tile, of all that the settling depends on.
#[derive(Debug, Clone, Default, PartialEq, Hash)]
pub struct Marks(BTreeMap<TileKey, u64>);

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
        let keys: Vec<TileKey> = pkg.tiles.keys().copied().collect();
        let marks = ocw_worldgen::par::map(&keys, ocw_worldgen::par::threads(), |k| {
            let mut h = hasher();
            for y in &pkg.tiles[k].heights {
                y.to_bits().hash(&mut h);
            }
            for (i, l) in (pkg.landuse.iter())
                .filter_map(|l| l.tiles.get(k))
                .flat_map(|t| &t.water)
            {
                (i, l.to_bits()).hash(&mut h);
            }
            cuts.get(k).hash(&mut h);
            h.finish()
        });
        Self(keys.into_iter().zip(marks).collect())
    }

    fn digest(&self) -> String {
        let mut h = hasher();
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
    /// since these marks and the ones beside them (the vertices of a border
    /// are both's, and the ground in front of a portal is cut up to 60 m
    /// on).
    pub fn changed(&self, pkg: &WorldPackage) -> BTreeSet<TileKey> {
        let now = Self::of(pkg);
        (now.0.iter())
            .filter(|(k, m)| self.0.get(k) != Some(m))
            .flat_map(|(k, _)| {
                (-1..=1).flat_map(move |x| {
                    (-1..=1).map(move |z| TileKey {
                        x: k.x + x,
                        z: k.z + z,
                    })
                })
            })
            .filter(|k| now.0.contains_key(k))
            .collect()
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
