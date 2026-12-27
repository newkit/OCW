//! The loading screen of a streamed world (spec §14 Phase 10 B2): what is
//! done (manifest, road graph and sections, the first tiles), how much
//! came from the cache and how much over the network, the storage used.
//! Pure text, so the app only puts the lines on the screen.

use super::load::{LoadStats, Source};

/// Where a load is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Stage {
    #[default]
    Manifest,
    /// Header and sections: road graph, routes, land use, buildings …
    Base,
    /// The tiles around the start.
    FirstTiles,
    Riding,
    Failed,
}

/// The browser's storage for the cache.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Storage {
    /// Bytes in the chunk cache.
    pub used: u64,
    /// The cache's size budget.
    pub budget: u64,
    /// The browser's quota for the origin (all storage), if known.
    pub quota: Option<u64>,
    /// The browser keeps the storage under pressure (`persist()`).
    pub persisted: Option<bool>,
    /// No OPFS: chunks are not cached (a private window, an old browser).
    pub unavailable: bool,
}

/// Progress of loading one world.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LoadProgress {
    /// What `?world=` said.
    pub world: String,
    pub stage: Stage,
    /// The place's name as the page knows it before the map does (the
    /// join info's region; the browser's `window.ocwPlace`).
    pub place: Option<String>,
    /// "Liechtenstein (liechtenstein@21)", once the manifest is in.
    pub package: Option<String>,
    /// The trust line ("signed by …" or "NOT TRUSTED: …").
    pub trust: Option<String>,
    pub manifest_bytes: u64,
    /// Bytes of the base (header and sections): done / total.
    pub base_done: u64,
    pub base_total: u64,
    /// The first tiles: done / wanted.
    pub tiles_done: u32,
    pub tiles_wanted: u32,
    pub stats: LoadStats,
    pub storage: Option<Storage>,
    /// Time of each finished stage since the start (ms).
    pub manifest_ms: Option<f64>,
    pub base_ms: Option<f64>,
    pub first_tiles_ms: Option<f64>,
    pub error: Option<String>,
    /// Package file size (bytes), for "of 35.2 MB".
    pub package_bytes: u64,
    /// A grid zone's graph blocks (spec 4.7.4 *The browser's lean grid
    /// ride*): shown instead of the base's bytes.
    pub blocks: Option<super::grid::BlockProgress>,
    /// The long step under way, on the screen before it starts
    /// ("Preparing the roads …").
    pub step: Option<String>,
}

/// The maps' names before a map's own index is read: how a map's build,
/// package or region id starts → what a person calls the place. The page
/// has the same list for its own first lines (`apps/web/web/index.html`,
/// `PLACE_NAMES`; a test compares them). A map that is not listed is "the
/// map" until its own name is known: never the build's name.
pub const PLACE_NAMES: &[(&str, &str)] = &[
    ("liechtenstein", "Liechtenstein"),
    ("andorra", "Andorra"),
    ("tenerife", "Tenerife"),
    ("bf-north", "Black Forest (north)"),
    ("blackforest-north", "Black Forest (north)"),
    ("black-forest-north", "Black Forest (north)"),
    ("blackforest", "Black Forest"),
    ("black-forest", "Black Forest"),
];

/// The place a world's address or id names: `…/grid/
/// liechtenstein-nogl-20261220/root.json#32N`, `europe/spain/tenerife@21`,
/// `grid/32n/andorra` → its [`PLACE_NAMES`] name; `None`: nothing in it a
/// person would know.
pub fn place_name(spec: &str) -> Option<&'static str> {
    let path = spec.split(['#', '?']).next().unwrap_or(spec);
    // Not the site's name.
    let path = path
        .split_once("://")
        .map_or(path, |(_, p)| p.split_once('/').map_or("", |(_, p)| p));
    path.rsplit('/').find_map(|part| {
        let part = part.split('@').next().unwrap_or(part).to_ascii_lowercase();
        PLACE_NAMES
            .iter()
            .find(|(id, _)| {
                part.strip_prefix(id)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
            })
            .map(|(_, name)| *name)
    })
}

/// The name in a loaded map's `Name (id@version)`, without the id; `None`
/// for one that is only a UTM zone ("32N": a grid without a name).
fn own_name(package: &str) -> Option<&str> {
    let name = match package.rsplit_once(" (") {
        Some((name, id)) if id.ends_with(')') && id.contains('@') => name,
        _ => package,
    }
    .trim();
    let zone = name.len() <= 3
        && name.ends_with(['N', 'S'])
        && name[..name.len() - 1].parse::<u8>().is_ok();
    (!name.is_empty() && !zone).then_some(name)
}

/// The resident-block counter of a lean grid ride (spec 4.7.5 E2), as the
/// HUD's status line and the log show it in both apps: "road blocks 3 of
/// 168 (5 dropped), 12 MB".
pub fn blocks_line(st: &ocw_world::grid::part::PartStats, zone_blocks: usize) -> String {
    format!(
        "road blocks {} of {zone_blocks} ({} dropped), {}",
        st.blocks,
        st.dropped,
        mb(st.live_bytes + st.tombstone_bytes)
    )
}

/// `12.3 MB` (10^6 bytes, as browsers show storage).
pub fn mb(bytes: u64) -> String {
    let m = bytes as f64 / 1e6;
    if m >= 100.0 {
        format!("{m:.0} MB")
    } else if m >= 1.0 || bytes == 0 {
        format!("{m:.1} MB")
    } else {
        format!("{:.0} kB", bytes as f64 / 1e3)
    }
}

impl LoadProgress {
    pub fn new(world: &str) -> Self {
        Self {
            world: world.into(),
            ..Self::default()
        }
    }

    /// A grid zone's graph blocks so far: the zone's display name
    /// becomes the world's name, the stage the base's.
    pub fn set_blocks(&mut self, b: &super::grid::BlockProgress) {
        self.stage = Stage::Base;
        self.package = Some(b.name.clone());
        self.blocks = Some(b.clone());
    }

    /// Counts a chunk (base or first tiles).
    pub fn chunk(&mut self, bytes: u64, source: Source) {
        match source {
            Source::Cache => {
                self.stats.cache_bytes += bytes;
                self.stats.cache_chunks += 1;
            }
            Source::Network => {
                self.stats.network_bytes += bytes;
                self.stats.network_chunks += 1;
            }
        }
    }

    fn done(at: Option<f64>) -> String {
        at.map_or(String::new(), |ms| format!(" ({:.1} s)", ms / 1000.0))
    }

    /// The loading screen's title: "Loading Liechtenstein" – the map's own
    /// name once it is read, before that the place's ([`place_name`]),
    /// else "Loading the map …"; never a build's name, a version or a
    /// zone.
    pub fn title(&self) -> String {
        self.package
            .as_deref()
            .and_then(own_name)
            .or(self.place.as_deref().filter(|p| !p.is_empty()))
            .or_else(|| place_name(&self.world))
            .map_or_else(
                || "Loading the map …".to_owned(),
                |name| format!("Loading {name}"),
            )
    }

    /// The loading screen, one line each (the title first).
    pub fn lines(&self) -> Vec<String> {
        let mark = |stage: Stage| {
            if self.stage == Stage::Failed {
                "  "
            } else if self.stage > stage {
                "✓ "
            } else if self.stage == stage {
                "… "
            } else {
                "  "
            }
        };
        let grid = super::grid::is_grid_url(&self.world);
        let mut out = vec![self.title()];
        out.push(format!(
            "{}manifest{}{}",
            mark(Stage::Manifest),
            if self.manifest_bytes > 0 {
                format!(" {}", mb(self.manifest_bytes))
            } else {
                String::new()
            },
            Self::done(self.manifest_ms)
        ));
        if let Some(t) = &self.trust {
            out.push(format!("  {t}"));
        }
        match &self.blocks {
            Some(b) => out.push(format!(
                "{}{}{}",
                mark(Stage::Base),
                b.line(),
                Self::done(self.base_ms)
            )),
            None if grid => out.push(format!(
                "{}map blocks: reading the world's index",
                mark(Stage::Base)
            )),
            None => out.push(format!(
                "{}road graph, routes, land use, buildings: {} of {}{}",
                mark(Stage::Base),
                mb(self.base_done),
                mb(self.base_total),
                Self::done(self.base_ms)
            )),
        }
        if let Some(step) = &self.step {
            out.push(format!("… {step}"));
        }
        // Never "first tiles: 0 of 0": the count comes with the road
        // network (the user's log of 2026-12-14).
        out.push(if self.tiles_wanted == 0 {
            format!("{}first tiles: after the roads", mark(Stage::FirstTiles))
        } else {
            format!(
                "{}first tiles: {} of {}{}{}",
                mark(Stage::FirstTiles),
                self.tiles_done,
                self.tiles_wanted,
                self.blocks.as_ref().map_or(String::new(), |b| format!(
                    " (of the zone's {})",
                    b.zone_tiles
                )),
                Self::done(self.first_tiles_ms)
            )
        });
        let s = &self.stats;
        out.push(format!(
            "from cache {} ({} chunks), from network {} ({} chunks){}",
            mb(s.cache_bytes),
            s.cache_chunks,
            mb(s.network_bytes),
            s.network_chunks,
            if self.package_bytes > 0 {
                format!(", package {}", mb(self.package_bytes))
            } else {
                String::new()
            }
        ));
        if let Some(st) = &self.storage {
            out.push(storage_line(st));
        }
        if let Some(e) = &self.error {
            // A world for a newer app (spec 4.7.5 E4a): the rider's notice
            // right under the heading, the details at the end.
            if let Some(n) = ocw_world::grid::format::update_notice(e) {
                out.insert(1, n);
            }
            out.push(format!("Error: {e}"));
        }
        out
    }

    /// One line for the log when the ride starts.
    pub fn summary(&self) -> String {
        let s = &self.stats;
        format!(
            "world ready: {} in {:.2} s (manifest {:.2} s, base {:.2} s), from cache {} in {} chunks, from network {} in {} chunks, {} requests",
            self.package.as_deref().unwrap_or(&self.world),
            self.first_tiles_ms.unwrap_or(0.0) / 1000.0,
            self.manifest_ms.unwrap_or(0.0) / 1000.0,
            self.base_ms.unwrap_or(0.0) / 1000.0,
            mb(s.cache_bytes),
            s.cache_chunks,
            mb(s.network_bytes),
            s.network_chunks,
            s.requests
        )
    }
}

/// "storage: 34.1 MB of 1074 MB cache budget (browser quota 60 GB, persistent)".
pub fn storage_line(st: &Storage) -> String {
    if st.unavailable {
        return "storage: no Origin Private File System here: the world is not cached".into();
    }
    let quota = st
        .quota
        .map_or(String::new(), |q| format!(", browser quota {}", mb(q)));
    let persisted = match st.persisted {
        Some(true) => ", persistent",
        Some(false) => ", may be cleared by the browser",
        None => "",
    };
    format!(
        "storage: {} of {} cache budget in OPFS{quota}{persisted}",
        mb(st.used),
        mb(st.budget)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(mb(35_229_420), "35.2 MB");
        assert_eq!(mb(1 << 30), "1074 MB");
        assert_eq!(mb(53), "0 kB");
        assert_eq!(mb(0), "0.0 MB");
        assert_eq!(mb(98_000), "98 kB");
    }

    /// Spec 4.7.4 *The browser's lean grid ride*: a grid load shows the
    /// graph blocks it fetches and their bytes (the bug of 2026-12-14:
    /// "0.0 MB of 0.0 MB, first tiles: 0 of 0" for minutes).
    #[test]
    fn a_grid_load_shows_its_blocks() {
        let mut p = LoadProgress::new("https://h.invalid/worlds/grid/bf-2pass/root.json#32N");
        p.stage = Stage::Base;
        let l = p.lines();
        assert_eq!(l[0], "Loading the map …", "not the URL, not the build");
        assert!(
            l.iter()
                .any(|x| x.contains("map blocks: reading the world's index")),
            "{l:?}"
        );
        assert!(!l.join("\n").contains("0.0 MB of 0.0 MB"), "{l:?}");
        let l = p.lines().join("\n");
        assert!(l.contains("first tiles: after the roads"), "{l}");
        assert!(!l.contains("0 of 0"), "{l}");
        p.set_blocks(&super::super::grid::BlockProgress {
            name: "Black Forest (north)".into(),
            zone_blocks: 42,
            zone_tiles: 8199,
            wanted: (0..42).collect(),
            wanted_bytes: 760_000_000,
            done: 12,
            done_bytes: 180_000_000,
            cached: 30,
            routes: Default::default(),
        });
        let l = p.lines().join("\n");
        assert!(l.starts_with("Loading Black Forest (north)"), "{l}");
        assert!(
            l.contains(
                "… Black Forest (north): map blocks 12 of 42, 180 of 760 MB (30 from cache)"
            ),
            "{l}"
        );
        p.step = Some("Preparing the roads …".into());
        assert!(p.lines().join("\n").contains("… Preparing the roads …"));
        p.step = None;
        p.stage = Stage::FirstTiles;
        p.tiles_wanted = 9;
        p.tiles_done = 4;
        let l = p.lines().join("\n");
        assert!(
            l.contains("… first tiles: 4 of 9 (of the zone's 8199)"),
            "{l}"
        );
        assert!(!l.contains("land use, buildings"), "{l}");
    }

    /// The title from the first moment to the ride (2026-12-26, the live
    /// site: "Loading world liechtenstein-nogl-20261220 (zone 32N)"): a
    /// name a person understands, never a build's name, version or zone.
    #[test]
    fn the_title_never_names_a_build_a_version_or_a_zone() {
        let grid = |v: &str| format!("https://files.invalid/worlds/grid/{v}/root.json#32N");
        for (spec, want) in [
            (grid("liechtenstein-nogl-20261220"), "Loading Liechtenstein"),
            (grid("tenerife-main-20261221"), "Loading Tenerife"),
            (
                grid("bf-north-20261220-p13"),
                "Loading Black Forest (north)",
            ),
            (grid("andorra-nogl-20261220"), "Loading Andorra"),
            ("europe/spain/tenerife@21".into(), "Loading Tenerife"),
            ("grid/32n/liechtenstein".into(), "Loading Liechtenstein"),
            (
                "https://h.invalid/europe/liechtenstein/21/manifest.json".into(),
                "Loading Liechtenstein",
            ),
            // Not known: no name at all rather than the build's.
            (grid("s3d-proof-20270101"), "Loading the map …"),
            (grid("2026.12.14"), "Loading the map …"),
            (
                "https://andorra.invalid/worlds/earth/versions/2026.12.22.2.json#48.79851,8.43595"
                    .into(),
                "Loading the map …",
            ),
        ] {
            let mut p = LoadProgress::new(&spec);
            assert_eq!(p.title(), want, "{spec}");
            assert_eq!(p.lines()[0], want, "{spec}");
            // The page knows the place (a join): its name.
            p.place = Some("Vaduz".into());
            assert_eq!(p.title(), "Loading Vaduz", "{spec}");
            // The map's own name wins; one without a name is not "32N".
            p.package = Some("32N".into());
            assert_eq!(p.title(), "Loading Vaduz", "{spec}");
            p.package = Some("Liechtenstein (liechtenstein@21)".into());
            assert_eq!(p.title(), "Loading Liechtenstein", "{spec}");
            p.package = Some("Black Forest (north, Karlsruhe)".into());
            assert_eq!(p.title(), "Loading Black Forest (north, Karlsruhe)");
        }
    }

    #[test]
    fn the_loading_screen_shows_each_stage() {
        let mut p = LoadProgress::new("liechtenstein");
        let l = p.lines();
        assert_eq!(l[0], "Loading Liechtenstein");
        assert!(l[1].starts_with("… manifest"), "{l:?}");
        p.package = Some("Liechtenstein (liechtenstein@21)".into());
        p.trust = Some("NOT TRUSTED: the package is not signed".into());
        p.manifest_bytes = 104_242;
        p.manifest_ms = Some(40.0);
        p.stage = Stage::Base;
        p.base_total = 11_223_000;
        p.base_done = 5_000_000;
        p.chunk(5_000_000, Source::Network);
        p.chunk(1_000, Source::Cache);
        p.package_bytes = 35_229_420;
        p.storage = Some(Storage {
            used: 5_001_000,
            budget: 1 << 30,
            quota: Some(60_000_000_000),
            persisted: Some(true),
            unavailable: false,
        });
        let l = p.lines();
        assert_eq!(l[0], "Loading Liechtenstein");
        assert_eq!(l[1], "✓ manifest 104 kB (0.0 s)");
        assert!(l[2].contains("NOT TRUSTED"));
        assert_eq!(
            l[3],
            "… road graph, routes, land use, buildings: 5.0 MB of 11.2 MB"
        );
        assert_eq!(l[4], "  first tiles: after the roads");
        assert_eq!(
            l[5],
            "from cache 1 kB (1 chunks), from network 5.0 MB (1 chunks), package 35.2 MB"
        );
        assert_eq!(
            l[6],
            "storage: 5.0 MB of 1074 MB cache budget in OPFS, browser quota 60000 MB, persistent"
        );
        p.stage = Stage::Failed;
        p.error = Some("tile 3,4 is damaged".into());
        let l = p.lines();
        assert!(l.last().unwrap().starts_with("Error: tile 3,4"));
        assert!(!l[1].starts_with('✓'));
        assert!(
            storage_line(&Storage {
                unavailable: true,
                ..Storage::default()
            })
            .contains("not cached")
        );
        assert!(p.summary().starts_with("world ready: Liechtenstein"));
    }
}
