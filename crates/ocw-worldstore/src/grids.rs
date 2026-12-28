//! The streamed grid worlds an app knows (spec 4.7.4, *Host a ride on a
//! grid world*): what Ride → Host a ride and World → Change world offer
//! now that single world packages are deprecated.
//!
//! - **The grid ridden now** ([`GridOrigin::Now`]): its version, zone and
//!   the routes its graph blocks carry.
//! - **The grids kept on this device** ([`GridOrigin::Kept`],
//!   [`KnownGrids`]): every grid version a ride opened is remembered in
//!   `<world cache>/stream/grids.json` with its name, zone and routes –
//!   its signed root, block manifests and blocks are in the stream cache
//!   then, so it opens offline too. The file only lists them: a ride (and
//!   a hosted ride) opens the version again and checks its signature.
//! - **The grids listed by the app's options** ([`GridOrigin::Listed`]):
//!   `--streamed-world NAME|URL[|ROUTE]` with a grid URL – routes unknown
//!   (but the one named) until a ride opened it.
//!
//! A grid's routes live in its graph blocks (the routes that start in a
//! block, `ocw_world::grid::cut`); since v9.97 the signed root lists them
//! too (`ocw_world::grid::routes`, spec 4.7.4 *The route list in the
//! root*), so a grid no ride opened shows its routes once its root was
//! read – [`GridWorld::with_root`] – and a kept one from the root kept
//! with it. Roots signed before carry no list: their routes are known
//! once a ride opened the zone, as before.
//!
//! Published per-region grids are gone (spec 4.7.5 *The earth is the only
//! published map*): one that a ride opened before, or an option names, is
//! never offered ([`listing`]). What is kept of it on this device stays
//! until the cache needs its room.
//!
//! The list and its entries are pure and wasm-safe; the file is native.

use serde::{Deserialize, Serialize};

use crate::stream::grid::{IndexKind, source_of, version_spec};

/// Where a grid world of the list comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum GridOrigin {
    /// The grid ridden now.
    Now,
    /// Opened by a ride on this device ([`KnownGrids`]).
    #[default]
    Kept,
    /// Named by the app's options (`--streamed-world`), not opened yet.
    Listed,
}

/// A zone of a grid version to ride or host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GridWorld {
    /// For people (the zone's world name).
    pub name: String,
    /// What `--world` takes: a version's `root.json` (a files site's URL
    /// or a path) with `#ZONE` – or, listed only, a grid's `…/grid/latest`
    /// (pinned when a ride opens it).
    pub spec: String,
    /// The version's name (`None`: a `latest` not opened yet).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// The UTM zone ("32N").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zone: Option<String>,
    /// The routes of its graph blocks (names), as the ride found them or
    /// the root lists them.
    #[serde(default)]
    pub routes: Vec<String>,
    /// The root's route list (length, climb, start …; empty for a root
    /// without one, or not read yet).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub route_list: Vec<ocw_world::grid::routes::ZoneRoute>,
    /// The signed root's SHA-256 (hex) the ride opened.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_sha256: Option<String>,
    #[serde(skip)]
    pub origin: GridOrigin,
}

impl GridWorld {
    /// The grid version a ride opened from `spec` (`…/grid/latest`, a
    /// version's `root.json` or a local grid's `grid.json`): the spec of
    /// that version and zone, so a later ride (or a hosted one) opens the
    /// same version its routes belong to. `None` for a package.
    pub fn opened(
        spec: &str,
        name: &str,
        version: &str,
        zone: &str,
        root_sha256: Option<String>,
        routes: Vec<String>,
    ) -> Option<Self> {
        let src = source_of(spec)?;
        let pinned = match src.kind {
            IndexKind::Latest => version_spec(spec, version)?,
            IndexKind::Root | IndexKind::Unsigned | IndexKind::EarthVersion => spec.to_owned(),
        };
        let pinned = if src.zone.is_none() && src.start.is_none() && !zone.is_empty() {
            format!("{pinned}#{}", zone.to_ascii_uppercase())
        } else {
            pinned
        };
        Some(Self {
            name: name.to_owned(),
            spec: pinned,
            version: (!version.is_empty()).then(|| version.to_owned()),
            zone: (!zone.is_empty()).then(|| zone.to_ascii_uppercase()),
            routes,
            route_list: Vec::new(),
            root_sha256,
            origin: GridOrigin::Now,
        })
    }

    /// With the root's route list `list` (spec 4.7.4 *The route list in
    /// the root*): its names become the routes (none dropped that the ride
    /// found); an empty list changes nothing.
    pub fn with_route_list(mut self, list: Vec<ocw_world::grid::routes::ZoneRoute>) -> Self {
        if list.is_empty() {
            return self;
        }
        let mut names: Vec<String> = list.iter().map(|r| r.name.clone()).collect();
        for r in &self.routes {
            if !names.contains(r) {
                names.push(r.clone());
            }
        }
        self.routes = names;
        self.route_list = list;
        self
    }

    /// What the root of a grid no ride opened said
    /// ([`crate::stream::grid::RootRoutes`]): its version, zone, root and
    /// route list; the spec is kept (a `latest` stays the newest).
    pub fn with_root(mut self, r: &crate::stream::grid::RootRoutes) -> Self {
        self.version.get_or_insert_with(|| r.version.clone());
        self.zone.get_or_insert_with(|| r.zone.clone());
        if self.root_sha256.is_none() && self.version.as_deref() == Some(&r.version) {
            self.root_sha256 = Some(r.root_sha256.to_string());
        }
        self.with_route_list(r.routes.clone())
    }

    /// "12.4 km, 830 m up" of the route `name`, when the root lists it.
    pub fn route_detail(&self, name: &str) -> Option<String> {
        let r = self.route_list.iter().find(|r| r.name == name)?;
        let km = format!("{:.1} km", r.length_km);
        Some(if r.climb_m >= 1.0 {
            format!("{km}, {:.0} m up", r.climb_m)
        } else {
            km
        })
    }

    /// A grid the app's options name (`NAME|URL[|ROUTE]`); `None` when
    /// `url` names no grid (a package URL).
    pub fn listed(name: &str, url: &str, route: Option<&str>) -> Option<Self> {
        let src = source_of(url)?;
        let version = match src.kind {
            IndexKind::Root => src
                .dir
                .trim_end_matches(['/', '\\'])
                .rsplit(['/', '\\'])
                .next()
                .filter(|v| ocw_world::grid::root::check_version(v).is_ok())
                .map(str::to_owned),
            _ => None,
        };
        Some(Self {
            name: name.to_owned(),
            spec: url.to_owned(),
            version,
            zone: src.zone,
            routes: route.map(str::to_owned).into_iter().collect(),
            route_list: Vec::new(),
            root_sha256: None,
            origin: GridOrigin::Listed,
        })
    }

    /// "grid 32N, version V" (what is known of it).
    pub fn detail(&self) -> String {
        let zone = self
            .zone
            .as_deref()
            .map_or_else(|| "grid".to_owned(), |z| format!("grid {z}"));
        match &self.version {
            Some(v) => format!("{zone}, {v}"),
            None => format!("{zone}, newest"),
        }
    }
}

/// The grid worlds to offer: the one ridden now, then those kept on this
/// device (most recently opened first), then the listed ones – each spec
/// once (the first wins); names shared by several entries get their
/// version, so every row says which one it is. A published grid is left
/// out ([`crate::retired`]).
pub fn listing(now: Option<GridWorld>, kept: &[GridWorld], listed: &[GridWorld]) -> Vec<GridWorld> {
    let mut out: Vec<GridWorld> = Vec::new();
    let all = now
        .into_iter()
        .map(|g| GridWorld {
            origin: GridOrigin::Now,
            ..g
        })
        .chain(kept.iter().cloned().map(|g| GridWorld {
            origin: GridOrigin::Kept,
            ..g
        }))
        .chain(listed.iter().cloned().map(|g| GridWorld {
            origin: GridOrigin::Listed,
            ..g
        }));
    for g in all {
        if crate::retired::is_published_grid(&g.spec) {
            continue;
        }
        if !out.iter().any(|o| o.spec == g.spec) {
            out.push(g);
        }
    }
    let names: Vec<String> = out.iter().map(|g| g.name.clone()).collect();
    for g in &mut out {
        if names.iter().filter(|n| **n == g.name).count() > 1 {
            g.name = format!("{} ({})", g.name, g.version.as_deref().unwrap_or("newest"));
        }
    }
    out
}

#[cfg(not(target_arch = "wasm32"))]
pub use file::{KNOWN_FILE, KnownGrids, MAX_KEPT};

#[cfg(not(target_arch = "wasm32"))]
mod file {
    use std::path::{Path, PathBuf};

    use serde::{Deserialize, Serialize};

    use super::GridWorld;

    /// The list's file name under `<world cache>/stream/`.
    pub const KNOWN_FILE: &str = "grids.json";
    /// Grid versions remembered, at most (the oldest opened go first).
    pub const MAX_KEPT: usize = 24;

    #[derive(Serialize, Deserialize)]
    struct Doc {
        format: u32,
        grids: Vec<GridWorld>,
    }

    /// The grid versions rides opened on this device.
    #[derive(Debug, Clone)]
    pub struct KnownGrids {
        path: PathBuf,
    }

    impl KnownGrids {
        pub fn new(path: impl Into<PathBuf>) -> Self {
            Self { path: path.into() }
        }

        /// `<world cache>/stream/grids.json`.
        pub fn in_cache(cache_root: &Path) -> Self {
            Self::new(
                cache_root
                    .join(crate::stream::disk::STREAM_DIR)
                    .join(KNOWN_FILE),
            )
        }

        pub fn path(&self) -> &Path {
            &self.path
        }

        /// The kept grids, most recently opened first (none when the file
        /// is missing or unreadable: it is only a list).
        pub fn load(&self) -> Vec<GridWorld> {
            std::fs::read(&self.path)
                .ok()
                .and_then(|b| serde_json::from_slice::<Doc>(&b).ok())
                .map(|d| d.grids)
                .unwrap_or_default()
        }

        /// Puts `g` first (replacing the entry of its spec); written only
        /// when the list changed. `Ok(true)`: written.
        pub fn remember(&self, mut g: GridWorld) -> Result<bool, String> {
            g.origin = super::GridOrigin::Kept;
            let mut grids = self.load();
            if grids.first() == Some(&g) {
                return Ok(false);
            }
            grids.retain(|o| o.spec != g.spec);
            grids.insert(0, g);
            grids.truncate(MAX_KEPT);
            let doc = Doc { format: 1, grids };
            let text = serde_json::to_vec_pretty(&doc).map_err(|e| e.to_string())?;
            crate::stream::disk::write_atomic(&self.path, &text)?;
            Ok(true)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A grid built here, served on this computer.
    const SITE: &str = "http://127.0.0.1:9/worlds/grid";

    fn opened(version: &str, routes: &[&str]) -> GridWorld {
        GridWorld::opened(
            &format!("{SITE}/latest"),
            "Fictional Valley",
            version,
            "32N",
            Some("ab".repeat(32)),
            routes.iter().map(|r| (*r).to_owned()).collect(),
        )
        .unwrap()
    }

    #[test]
    fn an_opened_latest_is_kept_as_its_version_and_zone() {
        let g = opened("2026.12.14", &["Up the Hill"]);
        assert_eq!(g.spec, format!("{SITE}/2026.12.14/root.json#32N"));
        assert_eq!(g.version.as_deref(), Some("2026.12.14"));
        assert_eq!(g.detail(), "grid 32N, 2026.12.14");
        // A version's root keeps its zone; a package is no grid.
        let r = GridWorld::opened(
            &format!("{SITE}/v1/root.json#32N"),
            "X",
            "v1",
            "32N",
            None,
            vec![],
        )
        .unwrap();
        assert_eq!(r.spec, format!("{SITE}/v1/root.json#32N"));
        assert!(
            GridWorld::opened("worlds/valley.ocwpkg", "X", "v1", "32N", None, vec![]).is_none()
        );
        assert!(GridWorld::listed("Valley", "https://x.invalid/valley.ocwpkg", None).is_none());
        let l = GridWorld::listed(
            "Valley",
            &format!("{SITE}/v2/root.json#32N"),
            Some("Lake Loop"),
        )
        .unwrap();
        assert_eq!(
            (l.version.as_deref(), l.zone.as_deref()),
            (Some("v2"), Some("32N"))
        );
        assert_eq!(l.routes, ["Lake Loop"]);
        let latest = GridWorld::listed("Valley", &format!("{SITE}/latest"), None).unwrap();
        assert_eq!(latest.detail(), "grid, newest");
    }

    #[test]
    fn the_listing_puts_now_first_and_names_each_version() {
        let now = opened("v2", &["Up the Hill", "Lake Loop"]);
        let kept = vec![opened("v2", &[]), opened("v1", &["Up the Hill"])];
        let listed =
            vec![GridWorld::listed("Fictional Valley", &format!("{SITE}/latest"), None).unwrap()];
        let l = listing(Some(now), &kept, &listed);
        assert_eq!(
            l.iter()
                .map(|g| (g.name.as_str(), g.origin))
                .collect::<Vec<_>>(),
            [
                ("Fictional Valley (v2)", GridOrigin::Now),
                ("Fictional Valley (v1)", GridOrigin::Kept),
                ("Fictional Valley (newest)", GridOrigin::Listed),
            ]
        );
        assert_eq!(
            l[0].routes,
            ["Up the Hill", "Lake Loop"],
            "now's routes win"
        );
        assert!(listing(None, &[], &[]).is_empty());
    }

    /// A published grid kept from an app of before, or named by an option,
    /// is not offered (spec 4.7.5); the file still lists it.
    #[test]
    fn published_grids_are_not_offered() {
        let old = |v: &str| GridWorld {
            spec: format!("https://files.invalid/worlds/grid/{v}/root.json#32N"),
            ..opened(v, &["Up the Hill"])
        };
        let l = listing(
            Some(old("v3")),
            &[old("v2"), opened("v1", &[])],
            &[old("v4")],
        );
        assert_eq!(l.len(), 1);
        assert!(l[0].spec.starts_with(SITE));
    }

    #[test]
    fn known_grids_are_remembered_newest_first_and_capped() {
        let dir = tempfile::tempdir().unwrap();
        let k = KnownGrids::in_cache(dir.path());
        assert!(k.load().is_empty(), "no file: no grids");
        assert!(k.remember(opened("v1", &["A"])).unwrap());
        assert!(!k.remember(opened("v1", &["A"])).unwrap(), "unchanged");
        assert!(k.remember(opened("v2", &["A", "B"])).unwrap());
        assert!(k.remember(opened("v1", &["A", "C"])).unwrap());
        let l = k.load();
        assert_eq!(
            l.iter()
                .map(|g| (g.version.clone().unwrap(), g.routes.len()))
                .collect::<Vec<_>>(),
            [("v1".to_string(), 2), ("v2".to_string(), 2)]
        );
        assert_eq!(l[0].origin, GridOrigin::Kept);
        for i in 0..(MAX_KEPT + 5) {
            k.remember(opened(&format!("v{}", i + 10), &[])).unwrap();
        }
        assert_eq!(k.load().len(), MAX_KEPT);
        std::fs::write(k.path(), b"not json").unwrap();
        assert!(k.load().is_empty(), "a broken file lists nothing");
    }
}
