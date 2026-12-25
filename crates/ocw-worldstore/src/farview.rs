//! Which far-view tiles to fetch and keep (spec 4.7.4 S-3b, Q12): the
//! pyramid's L1, L2 and L3 tiles around the rider out to the render
//! distance's upper limit (at most 400 km: L1 to about a quarter of it,
//! at most 30 km, L2 to 120 km, L3 beyond; `ocw_world::lod::Reach`), from
//! the version's `lod.json`; the files are checked against their SHA-256
//! before they are used. Pure (the apps fetch: files and HTTP on the
//! desktop, `fetch` in the browser).

use std::collections::{BTreeSet, HashMap, HashSet};

use ocw_world::lod::index::fetch_radii;
use ocw_world::lod::index::{LodEntry, LodIndex};
use ocw_world::lod::{Level, LodName, LodTile};

/// The far view of one index.
#[derive(Debug)]
pub struct FarViewPlan {
    pub index: LodIndex,
    /// The index's URL or folder (paths are relative to it).
    pub base: String,
    /// How far each level is fetched (m: L1, L2, L3).
    radii: [f64; 3],
    /// Where the wanted set was worked out last (lat, lon).
    at: Option<(f64, f64)>,
    wanted: Vec<LodName>,
    /// Fetched and decoded.
    have: HashSet<LodName>,
    /// Asked for, not answered yet.
    pending: HashSet<LodName>,
    /// Failed: not asked again (a damaged or missing file, or one that
    /// failed [`Self::max_tries`] times).
    failed: HashMap<LodName, String>,
    /// Failed on the way: how often, and when it is asked for again (s).
    retry: HashMap<LodName, (u32, f64)>,
    /// Give a tile up after this many failed tries (`None`: never, the
    /// pauses stay at their longest).
    max_tries: Option<u32>,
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
    /// The plan for the render distance's unlimited (400 km).
    pub fn new(index: LodIndex, base: impl Into<String>) -> Self {
        Self::with_radii(index, base, fetch_radii(None))
    }

    /// L1 to `l1_m`, L2 to `l2_m`, no L3 (the globe's near view).
    pub fn with_ranges(index: LodIndex, base: impl Into<String>, l1_m: f64, l2_m: f64) -> Self {
        Self::with_radii(index, base, [l1_m, l2_m, 0.0])
    }

    /// Each level to its radius (m: L1, L2, L3).
    pub fn with_radii(index: LodIndex, base: impl Into<String>, radii: [f64; 3]) -> Self {
        Self {
            index,
            base: base.into(),
            radii,
            at: None,
            wanted: Vec::new(),
            have: HashSet::new(),
            pending: HashSet::new(),
            failed: HashMap::new(),
            retry: HashMap::new(),
            max_tries: None,
        }
    }

    /// Gives a tile up after `n` failed tries.
    pub fn with_max_tries(mut self, n: u32) -> Self {
        self.max_tries = Some(n);
        self
    }

    /// The tiles held were dropped by the caller: they are asked for again
    /// at the next update. What is on the way or failed stays.
    pub fn forget_tiles(&mut self) {
        self.have.clear();
        self.at = None;
    }

    /// How far each level is fetched (m: L1, L2, L3).
    pub fn radii(&self) -> [f64; 3] {
        self.radii
    }

    /// The render distance's upper limit changed (spec 4.7.4 Q12: the data
    /// follow the setting): the levels' radii; the wanted set is worked out
    /// again at the next update (and what lies beyond the new radii and
    /// their margins is dropped).
    pub fn set_radii(&mut self, radii: [f64; 3]) {
        if radii != self.radii {
            self.radii = radii;
            self.at = None;
        }
    }

    /// A longer index of the same version (an earth ride reads the far
    /// view's lists as it moves, spec 4.7.5 *E4e – built*): what is held,
    /// waited for or failed stays; the wanted set is worked out again at
    /// the next update.
    pub fn set_index(&mut self, index: LodIndex) {
        self.index = index;
        self.at = None;
    }

    /// The URL (or path) of a tile's file.
    pub fn url(&self, e: &LodEntry) -> String {
        join(&self.base, &e.path)
    }

    /// The rider is at (lat, lon) at `now_s` (any clock that only goes
    /// forward, s): the tiles to fetch and those to drop. The wanted set is
    /// worked out again only after [`REPLAN_M`].
    pub fn update(&mut self, lat: f64, lon: f64, now_s: f64, max_fetch: usize) -> FarViewStep {
        let mut step = FarViewStep::default();
        let moved = self
            .at
            .is_none_or(|(a, b)| approx_m((a, b), (lat, lon)) > REPLAN_M);
        if moved {
            self.at = Some((lat, lon));
            // Keep a margin before dropping (no flicker at the edge): a
            // tile of each level.
            let keep_radii: [f64; 3] = std::array::from_fn(|i| {
                let r = self.radii[i];
                if r > 0.0 {
                    r + Level::ALL[i].size_m()
                } else {
                    0.0
                }
            });
            let keep: BTreeSet<String> = self
                .index
                .around(lat, lon, keep_radii)
                .into_iter()
                .map(|e| e.name.clone())
                .collect();
            self.wanted = self
                .index
                .around(lat, lon, self.radii)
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
            if self.retry.get(n).is_some_and(|(_, at)| now_s < *at) {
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
        self.retry.remove(&name);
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

    /// A fetch failed at `now_s` (the clock of [`Self::update`]): asked for
    /// again after a pause that grows ([`crate::retry::pause`]), until
    /// [`Self::with_max_tries`]; a file that is not there (`missing`, a
    /// 404) is not asked for again.
    pub fn fetch_failed(&mut self, name: LodName, why: &str, missing: bool, now_s: f64) {
        self.pending.remove(&name);
        let n = self.retry.get(&name).map_or(0, |(n, _)| *n) + 1;
        if missing || self.max_tries.is_some_and(|m| n >= m) {
            self.retry.remove(&name);
            self.failed.insert(name, why.to_string());
        } else {
            let at = now_s + crate::retry::pause(n).as_secs_f64();
            self.retry.insert(name, (n, at));
        }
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
        for (level, r) in [
            (Level::L1, 40_000.0),
            (Level::L2, 140_000.0),
            (Level::L3, 420_000.0),
        ] {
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
            let step = plan.update(47.87, 8.0, 0.0, 64);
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
        let step = plan.update(47.87, 8.67, 0.0, 1000);
        assert!(!step.evict.is_empty() && !step.fetch.is_empty());
        assert!(step.evict.iter().all(|n| n.level != Level::L3));
        // Moving a few metres does not replan.
        for (n, _) in &step.fetch {
            plan.fetch_failed(*n, "no answer", false, 0.0);
        }
        let again = plan.update(47.8701, 8.6701, 0.0, 1000);
        assert!(again.evict.is_empty());
    }

    /// The data follow the render distance's upper limit (spec 4.7.4 Q12):
    /// 400 km asks for L3 tiles, 60 km for none and fewer L1 tiles; when
    /// the limit comes down, what lies beyond is dropped.
    #[test]
    fn the_plan_reaches_as_far_as_the_setting() {
        let (index, files) = index_and_files();
        let mut plan = FarViewPlan::new(index, "");
        assert_eq!(plan.radii(), [30_000.0, 120_000.0, 400_000.0]);
        let fill = |plan: &mut FarViewPlan| loop {
            let step = plan.update(47.87, 8.0, 0.0, 10_000);
            if step.fetch.is_empty() {
                break step;
            }
            for (name, path) in step.fetch {
                plan.arrived(name, &files[&path]).unwrap();
            }
        };
        fill(&mut plan);
        let (wanted_far, ..) = plan.counts();
        let l3 = plan.wanted.iter().filter(|n| n.level == Level::L3).count();
        assert!(l3 >= 100, "L3 to 400 km: {l3}");
        plan.set_radii(fetch_radii(Some(60_000.0)));
        assert_eq!(plan.radii(), [15_000.0, 60_000.0, 0.0]);
        let step = plan.update(47.87, 8.0, 0.0, 10_000);
        assert!(step.fetch.is_empty(), "nothing new to fetch");
        assert!(step.evict.iter().any(|n| n.level == Level::L3));
        assert!(step.evict.iter().any(|n| n.level == Level::L1));
        let (wanted_near, have, ..) = plan.counts();
        assert_eq!(have, wanted_near);
        assert!(wanted_near * 3 < wanted_far, "{wanted_near} {wanted_far}");
        // Back up: the far tiles are fetched again.
        plan.set_radii(fetch_radii(None));
        let step = plan.update(47.87, 8.0, 0.0, 10_000);
        assert!(step.fetch.iter().any(|(n, _)| n.level == Level::L3));
    }

    /// A tile that is not there is asked for once; one the network failed
    /// waits 2, 4, 8 … 60 s between its tries – for ever in a ride, up to
    /// the plan's most tries on the globe.
    #[test]
    fn a_failed_tile_is_asked_for_again_with_growing_pauses() {
        let tries = |missing: bool, max: Option<u32>, seconds: u32| {
            let (index, _) = index_and_files();
            let mut plan = FarViewPlan::new(index, "");
            if let Some(n) = max {
                plan = plan.with_max_tries(n);
            }
            let first = plan.update(47.87, 8.0, 0.0, 1).fetch[0].0;
            plan.fetch_failed(first, "failed", missing, 0.0);
            let mut at = vec![0];
            for s in 1..seconds {
                let now = f64::from(s);
                for (n, _) in plan.update(47.87, 8.0, now, 10_000).fetch {
                    if n == first {
                        at.push(s);
                        plan.fetch_failed(n, "failed", missing, now);
                    }
                }
            }
            (at, plan.failed.len())
        };
        assert_eq!(tries(true, None, 300), (vec![0], 1));
        assert_eq!(tries(false, Some(5), 300), (vec![0, 2, 6, 14, 30], 1));
        assert_eq!(
            tries(false, None, 200),
            (vec![0, 2, 6, 14, 30, 62, 122, 182], 0)
        );
    }

    #[test]
    fn a_damaged_file_is_refused_and_not_asked_for_again() {
        let (index, files) = index_and_files();
        let mut plan = FarViewPlan::new(index, "");
        let step = plan.update(47.87, 8.0, 0.0, 1);
        let (name, path) = step.fetch[0].clone();
        let mut bytes = files[&path].clone();
        let last = bytes.len() - 1;
        bytes[last] ^= 1;
        assert!(plan.arrived(name, &bytes).unwrap_err().contains("SHA-256"));
        let next = plan.update(47.87, 8.0, 0.0, 1);
        assert_ne!(next.fetch[0].0, name);
        assert_eq!(plan.counts().3, 1);
        assert_eq!(
            base_of("https://h.invalid/a/lod.json"),
            "https://h.invalid/a"
        );
        assert_eq!(join("D:\\w\\", "lod/x"), "D:\\w\\lod/x");
    }
}
