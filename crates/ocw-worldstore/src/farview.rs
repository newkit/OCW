//! Which far-view tiles to fetch and keep (spec 4.7.4 S-3b): the pyramid's
//! L1 tiles within 30 km and its L2 tiles within 120 km of the rider, from
//! the version's `lod.json`; the files are checked against their SHA-256
//! before they are used. Pure (the apps fetch: files and HTTP on the
//! desktop, `fetch` in the browser).

use std::collections::{BTreeSet, HashMap, HashSet};

use ocw_world::lod::index::{LodEntry, LodIndex};
use ocw_world::lod::{L1_RANGE_M, L2_RANGE_M, LodName, LodTile};

/// The far view of one index.
#[derive(Debug)]
pub struct FarViewPlan {
    pub index: LodIndex,
    /// The index's URL or folder (paths are relative to it).
    pub base: String,
    l1_m: f64,
    l2_m: f64,
    /// Where the wanted set was worked out last (lat, lon).
    at: Option<(f64, f64)>,
    wanted: Vec<LodName>,
    /// Fetched and decoded.
    have: HashSet<LodName>,
    /// Asked for, not answered yet.
    pending: HashSet<LodName>,
    /// Failed: not asked again (a damaged or missing file).
    failed: HashMap<LodName, String>,
}

/// The distance the rider moves before the wanted set is worked out again
/// (m).
pub const REPLAN_M: f64 = 1000.0;

/// What [`FarViewPlan::update`] asks for.
#[derive(Debug, Default, PartialEq)]
pub struct FarViewStep {
    /// Fetch these (nearest first, L2 before L1 of the same place).
    pub fetch: Vec<(LodName, String)>,
    /// Drop these from the far view (out of range).
    pub evict: Vec<LodName>,
}

impl FarViewPlan {
    pub fn new(index: LodIndex, base: impl Into<String>) -> Self {
        Self::with_ranges(index, base, L1_RANGE_M, L2_RANGE_M)
    }

    pub fn with_ranges(index: LodIndex, base: impl Into<String>, l1_m: f64, l2_m: f64) -> Self {
        Self {
            index,
            base: base.into(),
            l1_m,
            l2_m,
            at: None,
            wanted: Vec::new(),
            have: HashSet::new(),
            pending: HashSet::new(),
            failed: HashMap::new(),
        }
    }

    /// The URL (or path) of a tile's file.
    pub fn url(&self, e: &LodEntry) -> String {
        join(&self.base, &e.path)
    }

    /// The rider is at (lat, lon): the tiles to fetch and those to drop.
    /// The wanted set is worked out again only after [`REPLAN_M`].
    pub fn update(&mut self, lat: f64, lon: f64, max_fetch: usize) -> FarViewStep {
        let mut step = FarViewStep::default();
        let moved = self
            .at
            .is_none_or(|(a, b)| approx_m((a, b), (lat, lon)) > REPLAN_M);
        if moved {
            self.at = Some((lat, lon));
            // Keep a margin before dropping (no flicker at the edge).
            let keep: BTreeSet<String> = self
                .index
                .around(lat, lon, self.l1_m + 4000.0, self.l2_m + 16_000.0)
                .into_iter()
                .map(|e| e.name.clone())
                .collect();
            self.wanted = self
                .index
                .around(lat, lon, self.l1_m, self.l2_m)
                .into_iter()
                .filter_map(|e| LodName::parse(&e.name))
                .collect();
            let gone: Vec<LodName> = self
                .have
                .iter()
                .filter(|n| !keep.contains(&n.name()))
                .copied()
                .collect();
            for n in gone {
                self.have.remove(&n);
                step.evict.push(n);
            }
        }
        for n in &self.wanted {
            if step.fetch.len() >= max_fetch {
                break;
            }
            if self.have.contains(n) || self.pending.contains(n) || self.failed.contains_key(n) {
                continue;
            }
            if let Some(e) = self.index.entry(n) {
                step.fetch.push((*n, self.url(e)));
            }
        }
        for (n, _) in &step.fetch {
            self.pending.insert(*n);
        }
        step
    }

    /// A fetched file: checked against the index's size and SHA-256 and
    /// decoded. A bad file is not asked for again.
    pub fn arrived(&mut self, name: LodName, bytes: &[u8]) -> Result<LodTile, String> {
        self.pending.remove(&name);
        let r = self.check(&name, bytes);
        match &r {
            Ok(_) => {
                self.have.insert(name);
            }
            Err(e) => {
                self.failed.insert(name, e.clone());
            }
        }
        r
    }

    /// A fetch failed (the network): asked for again at the next update.
    pub fn fetch_failed(&mut self, name: LodName) {
        self.pending.remove(&name);
    }

    fn check(&self, name: &LodName, bytes: &[u8]) -> Result<LodTile, String> {
        let e = self
            .index
            .entry(name)
            .ok_or_else(|| format!("{}: not in the index", name.name()))?;
        if bytes.len() as u64 != e.size {
            return Err(format!(
                "{}: {} bytes, the index says {}",
                name.name(),
                bytes.len(),
                e.size
            ));
        }
        if ocw_world::manifest::sha256(bytes) != e.sha256 {
            return Err(format!("{}: SHA-256 does not match the index", name.name()));
        }
        let t = LodTile::decode(bytes).map_err(|err| format!("{}: {err}", name.name()))?;
        if t.name != *name {
            return Err(format!("{}: the file holds {}", name.name(), t.name.name()));
        }
        Ok(t)
    }

    /// Wanted, wanted and here, waiting, failed (tiles kept beyond the
    /// wanted set until they leave the eviction margin are not counted).
    pub fn counts(&self) -> (usize, usize, usize, usize) {
        (
            self.wanted.len(),
            self.wanted.iter().filter(|n| self.have.contains(n)).count(),
            self.pending.len(),
            self.failed.len(),
        )
    }

    /// All wanted tiles are here (or failed).
    pub fn settled(&self) -> bool {
        self.pending.is_empty()
            && self
                .wanted
                .iter()
                .all(|n| self.have.contains(n) || self.failed.contains_key(n))
    }
}

/// `base` joined with a relative `path` (URL or folder).
pub fn join(base: &str, path: &str) -> String {
    if base.is_empty() {
        path.to_string()
    } else if base.ends_with('/') || base.ends_with('\\') {
        format!("{base}{path}")
    } else {
        format!("{base}/{path}")
    }
}

/// The index URL's folder: `…/lod.json` → `…`.
pub fn base_of(index_url: &str) -> String {
    match index_url.rfind(['/', '\\']) {
        Some(i) => index_url[..i].to_string(),
        None => String::new(),
    }
}

fn approx_m(a: (f64, f64), b: (f64, f64)) -> f64 {
    let dlat = (b.0 - a.0).to_radians() * 6_371_000.0;
    let dlon = (b.1 - a.1).to_radians() * 6_371_000.0 * a.0.to_radians().cos();
    dlat.hypot(dlon)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_world::geo::UtmZone;
    use ocw_world::lod::index::LodIndex;
    use ocw_world::lod::{Level, LodTile, Sources};

    fn index_and_files() -> (LodIndex, HashMap<String, Vec<u8>>) {
        let zone = UtmZone::new(32, false).unwrap();
        let (e, n) = zone.forward(47.87, 8.0);
        let mut files = HashMap::new();
        let mut tiles = Vec::new();
        for (level, r) in [(Level::L1, 40_000.0), (Level::L2, 140_000.0)] {
            for name in ocw_world::lod::tiles_within(level, zone, e, n, r) {
                let mut t = LodTile::empty(name);
                t.sources = Sources {
                    level0: false,
                    dem: true,
                };
                t.heights.fill(500.0);
                let bytes = t.encode();
                tiles.push(LodEntry {
                    name: name.name(),
                    path: name.path(),
                    size: bytes.len() as u64,
                    sha256: ocw_world::manifest::sha256(&bytes),
                    from: "dem".into(),
                    sea: false,
                });
                files.insert(name.path(), bytes);
            }
        }
        let index = LodIndex {
            tiles,
            ..LodIndex::default()
        };
        (index, files)
    }

    #[test]
    fn fetches_the_far_view_around_the_rider_and_drops_what_is_left_behind() {
        let (index, files) = index_and_files();
        let mut plan = FarViewPlan::new(index, "https://files.example.invalid/grid/1");
        let mut got = 0;
        loop {
            let step = plan.update(47.87, 8.0, 64);
            if step.fetch.is_empty() {
                break;
            }
            for (name, url) in step.fetch {
                assert!(url.starts_with("https://files.example.invalid/grid/1/lod/"));
                let path = url.trim_start_matches("https://files.example.invalid/grid/1/");
                plan.arrived(name, &files[path]).unwrap();
                got += 1;
            }
        }
        let (wanted, have, pending, failed) = plan.counts();
        assert_eq!((have, pending, failed), (wanted, 0, 0));
        assert!(plan.settled() && got == wanted && wanted > 300);
        // 50 km east: tiles behind go, new ones come.
        let step = plan.update(47.87, 8.67, 1000);
        assert!(!step.evict.is_empty() && !step.fetch.is_empty());
        assert!(
            step.evict
                .iter()
                .all(|n| n.level == Level::L1 || n.level == Level::L2)
        );
        // Moving a few metres does not replan.
        for (n, _) in &step.fetch {
            plan.fetch_failed(*n);
        }
        let again = plan.update(47.8701, 8.6701, 1000);
        assert!(again.evict.is_empty());
    }

    #[test]
    fn a_damaged_file_is_refused_and_not_asked_for_again() {
        let (index, files) = index_and_files();
        let mut plan = FarViewPlan::new(index, "");
        let step = plan.update(47.87, 8.0, 1);
        let (name, path) = step.fetch[0].clone();
        let mut bytes = files[&path].clone();
        let last = bytes.len() - 1;
        bytes[last] ^= 1;
        assert!(plan.arrived(name, &bytes).unwrap_err().contains("SHA-256"));
        let next = plan.update(47.87, 8.0, 1);
        assert_ne!(next.fetch[0].0, name);
        assert_eq!(plan.counts().3, 1);
        assert_eq!(
            base_of("https://h.invalid/a/lod.json"),
            "https://h.invalid/a"
        );
        assert_eq!(join("D:\\w\\", "lod/x"), "D:\\w\\lod/x");
    }
}
