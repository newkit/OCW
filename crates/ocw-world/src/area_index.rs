//! The area index: the downloadable areas of a world version for the
//! region picker (spec 4.7.4 *Region downloads*, milestone R-1).
//!
//! `world-builder areas-index` writes it from OSM's
//! `boundary=administrative` relations and the built worlds; the apps read
//! it here (pure, wasm-safe) for the dropdowns (R-2) and the globe (R-3).
//!
//! **What it holds:** per area its id (ISO 3166-1 / 3166-2 where OSM has
//! one, else `osm-r<relation id>`), country, OSM `admin_level`, dropdown
//! level, parent, names (local and English), outline simplified to 100 m
//! (holes and exclaves kept), the tiles of each built world it covers
//! (run-length rows) plus the full-detail margin around it, its area, the
//! part of it actually built and the download size; the per-country level
//! table (`assets/area-levels.toml`, [`AreaLevels`]); the built worlds with
//! their tiles and the estimated bytes of each tile; and the *Ready-made
//! regions* (4.7.4 Q10 (a): Black Forest, Tenerife, Liechtenstein, Andorra
//! – each a set of tiles).
//!
//! **Tiles before the global grid (S-3):** a world is still a package with
//! its own projection, so an area's tiles are named per world (`tile X,Z`
//! of that package, [`TileRuns`]). A tile's *estimated bytes* are its own
//! chunk plus its share of the package-wide sections (in proportion to the
//! chunk), i.e. what the tile will weigh as an `.ocwtile` of the grid,
//! which carries those sections per tile; a package-based download (S-2)
//! fetches the whole base of each package it touches on top
//! ([`IndexedWorld::base_bytes`]).
//!
//! **The picker's rules** ([`AreaIndex::cascade`]): every dropdown starts
//! with "All" ([`Choice::All`]: everything below the dropdown above it); a
//! lower dropdown appears only when the one above names an area; a level
//! with a single built entry is folded into the path line; only built
//! areas are listed, sorted by name; a partly built area says its share
//! (4.7.4 Q9 (a): "Landkreis Lörrach – 40 % built, 160 MB").
//!
//! **File:** `areas.json` – `{"signed": {...}}` unsigned, or a
//! [`SignedDocument`] (`{"key", "signed", "signature"}`) signed under
//! [`AREA_INDEX_CONTEXT`] by a signing key of the world's root; shipped
//! zlib-deflated as `areas.json.deflate` ([`read_index`] takes both).
//! Outlines are derived from OpenStreetMap (ODbL, [`AreaIndex::attribution`]).

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use crate::manifest::{
    Attribution, Bounds, SignedDocument, SigningKeyClaims, SigningKeyPair, TrustStore, VerifyError,
};

/// Layout version of the index (`"format"`).
pub const AREA_INDEX_FORMAT: u32 = 1;
/// Prefix of the bytes the index signature covers.
pub const AREA_INDEX_CONTEXT: &[u8] = b"OCW area index v1\0";
/// File name of the index next to a world version's manifests.
pub const AREA_INDEX_FILE: &str = "areas.json";
/// The deflated file that is shipped and fetched.
pub const AREA_INDEX_DEFLATED_FILE: &str = "areas.json.deflate";
/// An area at least this built is listed without a share (4.7.4 Q9).
pub const FULLY_BUILT_SHARE: f64 = 0.95;
/// Most bytes an inflated index may have (a damaged or hostile file).
const MAX_INFLATED: usize = 256 << 20;

// ---------------------------------------------------------------------
// The level table (assets/area-levels.toml)
// ---------------------------------------------------------------------

/// One dropdown level of a country.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LevelDef {
    /// OSM `admin_level` of the boundaries that make this level.
    pub admin_level: u8,
    /// The level's name in the local language, e.g. "Regierungsbezirk".
    pub name: String,
    /// Its English name, e.g. "Government region".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_en: Option<String>,
    /// Where a parent has no boundary of this level: areas tagged
    /// `place=<this>` instead (Spain's islands: `island`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
    /// Only inside these areas (ids: ISO 3166-2 or `osm-r<relation>`);
    /// elsewhere the admin level means something else (Spain's level 7 is
    /// an island in the Canaries, a comarca in Catalonia).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub only_in: Option<Vec<String>>,
}

/// A country of the picker and its levels below the country.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CountryLevels {
    /// ISO 3166-1 alpha-2 code (OSM `ISO3166-1`).
    pub iso: String,
    /// English name (countries are shown by it).
    pub name_en: String,
    /// The levels below the country, top first; empty = country only.
    #[serde(default)]
    pub levels: Vec<LevelDef>,
}

/// A ready-made region as configured (4.7.4 Q10 (a)): built worlds by id.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReadyDef {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_en: Option<String>,
    /// World (package) ids.
    pub worlds: Vec<String>,
}

/// `assets/area-levels.toml`: the countries and their dropdown levels,
/// and the ready-made regions.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct AreaLevels {
    #[serde(default, rename = "country")]
    pub countries: Vec<CountryLevels>,
    #[serde(default)]
    pub ready: Vec<ReadyDef>,
}

impl AreaLevels {
    pub fn parse(text: &str) -> Result<Self, String> {
        let t: Self = toml::from_str(text).map_err(|e| e.message().to_string())?;
        let mut seen = HashSet::new();
        for c in &t.countries {
            if c.iso.len() != 2 || !c.iso.chars().all(|ch| ch.is_ascii_uppercase()) {
                return Err(format!(
                    "country {:?}: iso must be two capital letters",
                    c.iso
                ));
            }
            if !seen.insert(c.iso.clone()) {
                return Err(format!("country {} listed twice", c.iso));
            }
            let mut last = 2;
            for l in &c.levels {
                if l.admin_level <= last {
                    return Err(format!(
                        "country {}: admin levels must rise below the country (2)",
                        c.iso
                    ));
                }
                last = l.admin_level;
            }
        }
        Ok(t)
    }

    pub fn country(&self, iso: &str) -> Option<&CountryLevels> {
        self.countries.iter().find(|c| c.iso == iso)
    }
}

// ---------------------------------------------------------------------
// Tiles
// ---------------------------------------------------------------------

/// A set of tiles of one world as run-length rows: `[z, x0, len]` covers
/// the tiles `x0 .. x0 + len` of row `z`, sorted by `z`, then `x0`, never
/// overlapping or touching (canonical: equal sets have equal runs).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TileRuns(pub Vec<[i32; 3]>);

impl TileRuns {
    /// From tile keys `(x, z)` in any order, duplicates allowed.
    pub fn from_tiles(tiles: impl IntoIterator<Item = (i32, i32)>) -> Self {
        let mut v: Vec<(i32, i32)> = tiles.into_iter().map(|(x, z)| (z, x)).collect();
        v.sort_unstable();
        v.dedup();
        let mut runs: Vec<[i32; 3]> = Vec::new();
        for (z, x) in v {
            match runs.last_mut() {
                Some(r) if r[0] == z && r[1] + r[2] == x => r[2] += 1,
                _ => runs.push([z, x, 1]),
            }
        }
        Self(runs)
    }

    /// The tiles `(x, z)` in run order (row by row, west to east).
    pub fn iter(&self) -> impl Iterator<Item = (i32, i32)> + '_ {
        self.0
            .iter()
            .flat_map(|&[z, x0, n]| (x0..x0 + n).map(move |x| (x, z)))
    }

    pub fn len(&self) -> usize {
        self.0.iter().map(|r| r[2].max(0) as usize).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Position of a tile in [`Self::iter`]'s order.
    pub fn position(&self, (x, z): (i32, i32)) -> Option<usize> {
        let mut before = 0usize;
        for &[rz, x0, n] in &self.0 {
            if rz == z && (x0..x0 + n).contains(&x) {
                return Some(before + (x - x0) as usize);
            }
            if rz > z {
                return None;
            }
            before += n as usize;
        }
        None
    }

    pub fn contains(&self, tile: (i32, i32)) -> bool {
        self.position(tile).is_some()
    }

    pub fn union(&self, other: &TileRuns) -> TileRuns {
        Self::from_tiles(self.iter().chain(other.iter()))
    }
}

/// A built world (a package until the global grid) and its tiles.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IndexedWorld {
    /// Package id, e.g. `europe/spain/tenerife`.
    pub id: String,
    pub name: String,
    pub version: u64,
    /// Projection centre (lat, lon) of the package's local metres.
    pub origin: [f64; 2],
    /// The package's UTM frame where it is built in UTM (4.7.3 KP);
    /// absent: the local rule around `origin`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub utm: Option<crate::geo::UtmFrame>,
    pub tile_size_m: f64,
    /// The region box the package rides.
    pub bounds: Bounds,
    /// The package file's size.
    pub file_bytes: u64,
    /// Its header and package-wide sections (what a package-based
    /// download fetches besides the tiles).
    pub base_bytes: u64,
    /// Every tile of the package.
    pub tiles: TileRuns,
    /// Estimated bytes of each tile in [`TileRuns::iter`] order: its chunk
    /// plus its share of the package-wide sections.
    pub tile_bytes: Vec<u64>,
}

impl IndexedWorld {
    /// The projection of the tiles' metres.
    pub fn projection(&self) -> crate::geo::Projection {
        match self.utm {
            Some(f) => crate::geo::Projection::Utm(f),
            None => crate::geo::Projection::local(self.origin[0], self.origin[1]),
        }
    }

    /// (south, west, north, east) of a tile, degrees (for the globe).
    pub fn tile_bounds(&self, (x, z): (i32, i32)) -> [f64; 4] {
        let p = self.projection();
        let s = self.tile_size_m;
        let c = [
            [f64::from(x) * s, f64::from(z) * s],
            [f64::from(x + 1) * s, f64::from(z) * s],
            [f64::from(x + 1) * s, f64::from(z + 1) * s],
            [f64::from(x) * s, f64::from(z + 1) * s],
        ]
        .map(|q| p.unproject(q));
        [
            c.iter().map(|q| q.0).fold(f64::MAX, f64::min),
            c.iter().map(|q| q.1).fold(f64::MAX, f64::min),
            c.iter().map(|q| q.0).fold(f64::MIN, f64::max),
            c.iter().map(|q| q.1).fold(f64::MIN, f64::max),
        ]
    }

    /// Estimated bytes of a tile (0 when the world has no such tile).
    pub fn bytes_of(&self, tile: (i32, i32)) -> u64 {
        self.tiles
            .position(tile)
            .and_then(|i| self.tile_bytes.get(i))
            .copied()
            .unwrap_or(0)
    }
}

/// The tiles of one world an area takes.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct AreaTiles {
    /// [`IndexedWorld::id`].
    pub world: String,
    /// Tiles whose built part touches the area.
    pub tiles: TileRuns,
    /// Further tiles within the margin around the area (full detail up to
    /// the border, 4.7.4 *What a region download holds*).
    #[serde(default, skip_serializing_if = "TileRuns::is_empty")]
    pub margin: TileRuns,
}

// ---------------------------------------------------------------------
// Areas
// ---------------------------------------------------------------------

/// A polygon in (lat, lon) degrees: an outer ring and its holes, rings
/// closed implicitly.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Polygon {
    pub outer: Vec<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub holes: Vec<Vec<[f64; 2]>>,
}

/// Even-odd point in ring, (lat, lon).
fn in_ring(ring: &[[f64; 2]], [lat, lon]: [f64; 2]) -> bool {
    let mut inside = false;
    let n = ring.len();
    for i in 0..n {
        let (a, b) = (ring[i], ring[(i + n - 1) % n]);
        if (a[0] > lat) != (b[0] > lat) && lon < (b[1] - a[1]) * (lat - a[0]) / (b[0] - a[0]) + a[1]
        {
            inside = !inside;
        }
    }
    inside
}

impl Polygon {
    pub fn contains(&self, p: [f64; 2]) -> bool {
        in_ring(&self.outer, p) && !self.holes.iter().any(|h| in_ring(h, p))
    }

    pub fn points(&self) -> usize {
        self.outer.len() + self.holes.iter().map(Vec::len).sum::<usize>()
    }
}

/// One downloadable area: a country or an area of one of its levels.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Area {
    /// `DE`, `DE-BW`, `ES-CN`, … or `osm-r<relation id>`.
    pub id: String,
    /// ISO 3166-1 code of its country.
    pub country: String,
    /// 0 = the country, 1 = the table's first level, …
    pub level: u8,
    /// OSM `admin_level` (0 for an island by `place=island`).
    pub admin_level: u8,
    /// The OSM relation it comes from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub osm_relation: Option<i64>,
    /// The area of the level above that holds it; `None` for a country.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// OSM `name` (local language).
    pub name: String,
    /// OSM `name:en` where it differs from `name`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_en: Option<String>,
    /// Simplified outline (4.7.4: 100 m, holes and exclaves kept).
    pub outline: Vec<Polygon>,
    /// Its area, km².
    pub area_km2: f64,
    /// How much of it is built (inside a built world's region), km².
    pub built_km2: f64,
    /// The tiles it takes, per world.
    pub tiles: Vec<AreaTiles>,
    /// Estimated download size: its tiles and margin (overlaps once).
    pub bytes: u64,
}

impl Area {
    /// Built share 0 … 1.
    pub fn built_share(&self) -> f64 {
        if self.area_km2 <= 0.0 {
            return 0.0;
        }
        (self.built_km2 / self.area_km2).clamp(0.0, 1.0)
    }

    /// Fully built (shown without a share).
    pub fn fully_built(&self) -> bool {
        self.built_share() >= FULLY_BUILT_SHARE
    }

    pub fn is_country(&self) -> bool {
        self.parent.is_none()
    }

    /// The name shown: a country by its English name; others by the local
    /// name with the English one in brackets where it differs
    /// ("Canarias (Canary Islands)").
    pub fn display_name(&self) -> String {
        match (&self.name_en, self.is_country()) {
            (Some(en), true) => en.clone(),
            (Some(en), false) if *en != self.name => format!("{} ({en})", self.name),
            _ => self.name.clone(),
        }
    }

    /// A dropdown entry: "Landkreis Karlsruhe – 390 MB", or with the
    /// built share when partly built: "Landkreis Lörrach – 40 % built,
    /// 160 MB" (4.7.4 Q9 (a)).
    pub fn label(&self) -> String {
        if self.fully_built() {
            format!("{} – {}", self.display_name(), format_size(self.bytes))
        } else {
            format!(
                "{} – {} % built, {}",
                self.display_name(),
                share_percent(self.built_share()),
                format_size(self.bytes)
            )
        }
    }

    pub fn contains(&self, lat: f64, lon: f64) -> bool {
        self.outline.iter().any(|p| p.contains([lat, lon]))
    }

    /// (south, west, north, east) of the outline.
    pub fn bbox(&self) -> Option<[f64; 4]> {
        let mut it = self.outline.iter().flat_map(|p| p.outer.iter());
        let first = it.next()?;
        let mut b = [first[0], first[1], first[0], first[1]];
        for p in it {
            b[0] = b[0].min(p[0]);
            b[1] = b[1].min(p[1]);
            b[2] = b[2].max(p[0]);
            b[3] = b[3].max(p[1]);
        }
        Some(b)
    }
}

/// A built share as a whole percentage, never 0 for a listed area and
/// never 100 for one that is not fully built.
pub fn share_percent(share: f64) -> u32 {
    let p = (share * 100.0).round() as u32;
    if share < FULLY_BUILT_SHARE {
        p.clamp(1, 94)
    } else {
        p.min(100)
    }
}

/// "160 MB", "1.5 GB" (decimal units, as the download page counts).
pub fn format_size(bytes: u64) -> String {
    let mb = bytes as f64 / 1e6;
    if mb >= 1000.0 {
        format!("{:.1} GB", mb / 1000.0)
    } else if mb >= 10.0 {
        format!("{} MB", mb.round() as u64)
    } else {
        format!("{:.1} MB", mb.max(0.1))
    }
}

/// A ready-made region (4.7.4 Q10 (a)): a world or set of worlds by name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReadyRegion {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_en: Option<String>,
    /// Its worlds' regions, for the globe.
    pub outline: Vec<Polygon>,
    /// All tiles of its worlds.
    pub tiles: Vec<AreaTiles>,
    pub bytes: u64,
}

impl ReadyRegion {
    pub fn display_name(&self) -> String {
        self.name_en.clone().unwrap_or_else(|| self.name.clone())
    }
}

// ---------------------------------------------------------------------
// The index
// ---------------------------------------------------------------------

/// The area index of a world version (the signed part of `areas.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AreaIndex {
    /// [`AREA_INDEX_FORMAT`].
    pub format: u32,
    /// The world version it describes (e.g. `2026.12.05`).
    pub world_version: String,
    /// Seconds since the Unix epoch (checked against the signing key).
    pub created_unix_s: i64,
    /// Tool and version that built it.
    pub generator: String,
    /// © OpenStreetMap contributors (ODbL): the outlines are derived data.
    pub attribution: Vec<Attribution>,
    /// The full-detail margin around an area, km.
    pub margin_km: f64,
    /// The level table it was built with.
    pub countries: Vec<CountryLevels>,
    pub worlds: Vec<IndexedWorld>,
    /// Countries first, then each level, by name.
    pub areas: Vec<Area>,
    pub ready_made: Vec<ReadyRegion>,
}

/// What a dropdown entry chooses.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Choice<'a> {
    /// Everything below the dropdown above (always the first entry).
    All,
    Area(&'a Area),
}

impl Choice<'_> {
    pub fn label(&self) -> String {
        match self {
            Choice::All => "All".into(),
            Choice::Area(a) => a.label(),
        }
    }
}

/// One dropdown of the cascade.
#[derive(Debug, Clone, PartialEq)]
pub struct Dropdown<'a> {
    /// The area whose children it lists (`None`: the countries).
    pub parent: Option<&'a Area>,
    /// The level's name ("Country", "Regierungsbezirk", …).
    pub title: String,
    /// "All" first, then the built areas by name.
    pub options: Vec<Choice<'a>>,
    /// The option chosen ([`Choice::All`] unless an area is).
    pub chosen: Choice<'a>,
}

/// What the dropdowns show for a selection.
#[derive(Debug, Clone, PartialEq)]
pub struct Cascade<'a> {
    /// The selection's ancestors and itself, top first: the path line
    /// ("Germany › Baden-Württemberg"), folded levels included.
    pub path: Vec<&'a Area>,
    pub dropdowns: Vec<Dropdown<'a>>,
    /// The selected area; `None` = "All" countries.
    pub selection: Option<&'a Area>,
}

impl Cascade<'_> {
    /// "Germany › Baden-Württemberg › Regierungsbezirk Karlsruhe".
    pub fn path_line(&self) -> String {
        self.path
            .iter()
            .map(|a| a.display_name())
            .collect::<Vec<_>>()
            .join(" › ")
    }
}

/// The tiles and size of a download (several areas, overlaps once).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DownloadSet {
    /// World id → its tiles (area tiles and margins together).
    pub tiles: BTreeMap<String, TileRuns>,
    /// Estimated bytes of those tiles.
    pub bytes: u64,
}

impl DownloadSet {
    pub fn tile_count(&self) -> usize {
        self.tiles.values().map(TileRuns::len).sum()
    }
}

impl AreaIndex {
    pub fn area(&self, id: &str) -> Option<&Area> {
        self.areas.iter().find(|a| a.id == id)
    }

    pub fn world(&self, id: &str) -> Option<&IndexedWorld> {
        self.worlds.iter().find(|w| w.id == id)
    }

    /// The built countries, by English name.
    pub fn countries(&self) -> Vec<&Area> {
        self.children(None)
    }

    /// The built areas directly below `parent` (`None`: the countries),
    /// sorted by their shown name.
    pub fn children(&self, parent: Option<&str>) -> Vec<&Area> {
        let mut v: Vec<&Area> = self
            .areas
            .iter()
            .filter(|a| a.parent.as_deref() == parent && !a.tiles.is_empty())
            .collect();
        v.sort_by_key(|a| sort_key(&a.display_name()));
        v
    }

    /// The area and its ancestors, top first.
    pub fn ancestry(&self, id: &str) -> Vec<&Area> {
        let mut out = Vec::new();
        let mut cur = self.area(id);
        while let Some(a) = cur {
            if out.iter().any(|b: &&Area| b.id == a.id) {
                break; // a cycle in a damaged file
            }
            out.push(a);
            cur = a.parent.as_deref().and_then(|p| self.area(p));
        }
        out.reverse();
        out
    }

    /// Title of the dropdown listing the children of `parent`.
    fn level_title(&self, parent: Option<&Area>, children: &[&Area]) -> String {
        let Some(p) = parent else {
            return "Country".into();
        };
        let level = children.first().map_or(p.level + 1, |c| c.level);
        self.countries
            .iter()
            .find(|c| c.iso == p.country)
            .and_then(|c| c.levels.get(usize::from(level).wrapping_sub(1)))
            .map_or_else(|| "Area".into(), |l| l.name.clone())
    }

    /// The dropdowns for a selection (`None`: "All" countries; an unknown
    /// id counts as `None`). From the top: a level with one built entry is
    /// folded (no dropdown, the entry in the path line); otherwise a
    /// dropdown with "All" first; below an "All" no further dropdown.
    pub fn cascade(&self, selected: Option<&str>) -> Cascade<'_> {
        let chain = selected.map(|id| self.ancestry(id)).unwrap_or_default();
        let mut path = Vec::new();
        let mut dropdowns = Vec::new();
        let mut parent: Option<&Area> = None;
        loop {
            let options = self.children(parent.map(|p| p.id.as_str()));
            if options.is_empty() {
                break;
            }
            if options.len() == 1 {
                path.push(options[0]);
                parent = Some(options[0]);
                continue;
            }
            let chosen = options
                .iter()
                .find(|o| chain.iter().any(|c| c.id == o.id))
                .copied();
            let title = self.level_title(parent, &options);
            let mut opts = vec![Choice::All];
            opts.extend(options.iter().map(|a| Choice::Area(a)));
            dropdowns.push(Dropdown {
                parent,
                title,
                options: opts,
                chosen: chosen.map_or(Choice::All, Choice::Area),
            });
            match chosen {
                Some(a) => {
                    path.push(a);
                    parent = Some(a);
                }
                None => break,
            }
        }
        Cascade {
            selection: path.last().copied(),
            path,
            dropdowns,
        }
    }

    /// What "All" below `parent` downloads: the parent's tiles, or for the
    /// top level every country's.
    pub fn all_below(&self, parent: Option<&str>) -> DownloadSet {
        match parent {
            Some(id) => self.download_set(&[id]),
            None => {
                let ids: Vec<&str> = self.countries().iter().map(|a| a.id.as_str()).collect();
                self.download_set(&ids)
            }
        }
    }

    /// The tiles and estimated bytes of several areas or ready-made
    /// regions together, tiles they share counted once.
    pub fn download_set(&self, ids: &[&str]) -> DownloadSet {
        let mut tiles: BTreeMap<String, Vec<(i32, i32)>> = BTreeMap::new();
        for id in ids {
            let parts = self.area(id).map(|a| &a.tiles).or_else(|| {
                self.ready_made
                    .iter()
                    .find(|r| r.id == *id)
                    .map(|r| &r.tiles)
            });
            for t in parts.into_iter().flatten() {
                let e = tiles.entry(t.world.clone()).or_default();
                e.extend(t.tiles.iter());
                e.extend(t.margin.iter());
            }
        }
        let mut out = DownloadSet::default();
        for (world, list) in tiles {
            let runs = TileRuns::from_tiles(list);
            if let Some(w) = self.world(&world) {
                out.bytes += runs.iter().map(|t| w.bytes_of(t)).sum::<u64>();
            }
            out.tiles.insert(world, runs);
        }
        out
    }

    /// The areas whose outline holds the point, deepest first (a click on
    /// the globe picks the deepest one shown at its zoom).
    pub fn areas_at(&self, lat: f64, lon: f64) -> Vec<&Area> {
        let mut v: Vec<&Area> = self
            .areas
            .iter()
            .filter(|a| !a.tiles.is_empty() && a.contains(lat, lon))
            .collect();
        v.sort_by_key(|a| std::cmp::Reverse(a.level));
        v
    }

    /// Areas whose local or English name contains `query` (case and
    /// accents ignored), by depth then name.
    pub fn search(&self, query: &str) -> Vec<&Area> {
        let q = sort_key(query.trim());
        if q.is_empty() {
            return Vec::new();
        }
        let mut v: Vec<&Area> = self
            .areas
            .iter()
            .filter(|a| !a.tiles.is_empty())
            .filter(|a| {
                sort_key(&a.name).contains(&q)
                    || a.name_en
                        .as_deref()
                        .is_some_and(|e| sort_key(e).contains(&q))
            })
            .collect();
        v.sort_by_key(|a| (a.level, sort_key(&a.display_name())));
        v
    }

    /// The index's structure is sound: unique ids, parents that exist one
    /// level up the tree, tiles of known worlds, per-tile sizes complete.
    pub fn check(&self) -> Result<(), String> {
        if self.format != AREA_INDEX_FORMAT {
            return Err(format!(
                "area index format {} (expected {AREA_INDEX_FORMAT})",
                self.format
            ));
        }
        let mut ids = HashSet::new();
        for w in &self.worlds {
            if w.tile_bytes.len() != w.tiles.len() {
                return Err(format!("world {}: tile sizes do not match its tiles", w.id));
            }
        }
        for a in &self.areas {
            if !ids.insert(a.id.as_str()) {
                return Err(format!("area {} listed twice", a.id));
            }
        }
        for a in &self.areas {
            if let Some(p) = &a.parent {
                let parent = self
                    .area(p)
                    .ok_or_else(|| format!("area {}: unknown parent {p}", a.id))?;
                if parent.level >= a.level || parent.country != a.country {
                    return Err(format!("area {}: parent {p} is not above it", a.id));
                }
            } else if a.level != 0 {
                return Err(format!("area {} has no parent", a.id));
            }
            for t in &a.tiles {
                if self.world(&t.world).is_none() {
                    return Err(format!("area {}: unknown world {}", a.id, t.world));
                }
            }
        }
        Ok(())
    }

    /// The index file without a signature.
    pub fn to_unsigned_json(&self) -> String {
        let raw = serde_json::to_string(self).expect("serializable");
        format!("{{\"signed\":{raw}}}\n")
    }

    /// The index file signed by `key` under [`AREA_INDEX_CONTEXT`].
    pub fn to_signed_json(&self, key: &SigningKeyPair) -> String {
        let doc = key.sign_document(AREA_INDEX_CONTEXT, self);
        serde_json::to_string(&doc).expect("serializable") + "\n"
    }
}

/// Lower case without the common Latin accents, for sorting and search.
pub fn sort_key(s: &str) -> String {
    s.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ä' | 'ã' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'ö' | 'õ' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ñ' => 'n',
            'ç' => 'c',
            'ß' => 's',
            c => c,
        })
        .collect()
}

/// A read index file: the index and, if signed, its signature.
#[derive(Debug, Clone)]
pub struct LoadedAreaIndex {
    pub index: AreaIndex,
    signed: Option<SignedDocument>,
}

impl LoadedAreaIndex {
    pub fn is_signed(&self) -> bool {
        self.signed.is_some()
    }

    /// Checks the signature chain against `trust` at `now_unix_s`.
    pub fn verify(
        &self,
        trust: &TrustStore,
        now_unix_s: i64,
    ) -> Result<SigningKeyClaims, VerifyError> {
        let doc = self.signed.as_ref().ok_or(VerifyError::Unsigned)?;
        doc.verify(
            trust,
            AREA_INDEX_CONTEXT,
            self.index.created_unix_s,
            now_unix_s,
        )
    }
}

#[derive(Deserialize)]
struct Probe<'a> {
    #[serde(borrow)]
    signed: &'a RawValue,
    #[serde(default)]
    key: Option<serde_json::Value>,
}

/// Reads `areas.json` or its deflated form (zlib), signed or not, and
/// checks its structure ([`AreaIndex::check`]). The signature is checked
/// with [`LoadedAreaIndex::verify`].
pub fn read_index(bytes: &[u8]) -> Result<LoadedAreaIndex, String> {
    let first = bytes.iter().find(|b| !b.is_ascii_whitespace()).copied();
    let inflated;
    let text = if first == Some(b'{') {
        std::str::from_utf8(bytes).map_err(|e| e.to_string())?
    } else {
        inflated = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(bytes, MAX_INFLATED)
            .map_err(|e| format!("area index: not JSON and not deflated ({e:?})"))?;
        std::str::from_utf8(&inflated).map_err(|e| e.to_string())?
    };
    let probe: Probe<'_> = serde_json::from_str(text).map_err(|e| format!("area index: {e}"))?;
    let index: AreaIndex =
        serde_json::from_str(probe.signed.get()).map_err(|e| format!("area index: {e}"))?;
    index.check()?;
    let signed = if probe.key.is_some() {
        Some(serde_json::from_str::<SignedDocument>(text).map_err(|e| format!("area index: {e}"))?)
    } else {
        None
    };
    Ok(LoadedAreaIndex { index, signed })
}

/// The shipped form of an index file (zlib, level 9).
pub fn deflate_index(json: &str) -> Vec<u8> {
    miniz_oxide::deflate::compress_to_vec_zlib(json.as_bytes(), 9)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{RootKeyPair, SigningKeyPair};

    fn square(lat: f64, lon: f64, d: f64) -> Polygon {
        Polygon {
            outer: vec![
                [lat, lon],
                [lat, lon + d],
                [lat + d, lon + d],
                [lat + d, lon],
            ],
            holes: vec![],
        }
    }

    fn area(
        id: &str,
        parent: Option<&str>,
        level: u8,
        name: &str,
        built: f64,
        tiles: &[(i32, i32)],
    ) -> Area {
        Area {
            id: id.into(),
            country: "FX".into(),
            level,
            admin_level: [2, 4, 6][usize::from(level)],
            osm_relation: None,
            parent: parent.map(Into::into),
            name: name.into(),
            name_en: None,
            outline: vec![square(10.0, 10.0, 1.0)],
            area_km2: 100.0,
            built_km2: built,
            tiles: if tiles.is_empty() {
                vec![]
            } else {
                vec![AreaTiles {
                    world: "fx/world".into(),
                    tiles: TileRuns::from_tiles(tiles.iter().copied()),
                    margin: TileRuns::default(),
                }]
            },
            bytes: tiles.len() as u64 * 200_000,
        }
    }

    /// Fictionia: two states (one of them with a single district), five
    /// districts, one of them half built, one not built at all.
    fn fictionia() -> AreaIndex {
        let tiles = TileRuns::from_tiles((0..4).flat_map(|x| (0..3).map(move |z| (x, z))));
        let n = tiles.len();
        AreaIndex {
            format: AREA_INDEX_FORMAT,
            world_version: "2026.12.05".into(),
            created_unix_s: 1_780_000_000,
            generator: "test".into(),
            attribution: vec![Attribution::openstreetmap()],
            margin_km: 2.0,
            countries: vec![CountryLevels {
                iso: "FX".into(),
                name_en: "Fictionia".into(),
                levels: vec![
                    LevelDef {
                        admin_level: 4,
                        name: "Land".into(),
                        name_en: Some("State".into()),
                        place: None,
                        only_in: None,
                    },
                    LevelDef {
                        admin_level: 6,
                        name: "Kreis".into(),
                        name_en: Some("District".into()),
                        place: None,
                        only_in: None,
                    },
                ],
            }],
            worlds: vec![IndexedWorld {
                id: "fx/world".into(),
                name: "Fictionia".into(),
                version: 1,
                origin: [10.5, 10.5],
                utm: None,
                tile_size_m: 1000.0,
                bounds: Bounds {
                    south: 10.0,
                    west: 10.0,
                    north: 11.0,
                    east: 11.0,
                },
                file_bytes: n as u64 * 200_000,
                base_bytes: 0,
                tiles,
                tile_bytes: vec![200_000; n],
            }],
            areas: vec![
                {
                    let mut a = area(
                        "FX",
                        None,
                        0,
                        "Fiktionien",
                        50.0,
                        &[
                            (0, 0),
                            (1, 0),
                            (2, 0),
                            (3, 0),
                            (0, 1),
                            (1, 1),
                            (2, 1),
                            (3, 1),
                            (0, 2),
                            (1, 2),
                            (2, 2),
                            (3, 2),
                        ],
                    );
                    a.name_en = Some("Fictionia".into());
                    a
                },
                area(
                    "FX-NO",
                    Some("FX"),
                    1,
                    "Nordland",
                    60.0,
                    &[(0, 0), (1, 0), (2, 0), (3, 0), (0, 1), (1, 1)],
                ),
                area(
                    "FX-SU",
                    Some("FX"),
                    1,
                    "Südland",
                    40.0,
                    &[(2, 1), (3, 1), (0, 2), (1, 2), (2, 2), (3, 2)],
                ),
                area(
                    "osm-r1",
                    Some("FX-NO"),
                    2,
                    "Kreis Ahorn",
                    100.0,
                    &[(0, 0), (1, 0)],
                ),
                area(
                    "osm-r2",
                    Some("FX-NO"),
                    2,
                    "Kreis Birke",
                    50.0,
                    &[(2, 0), (3, 0)],
                ),
                area(
                    "osm-r3",
                    Some("FX-NO"),
                    2,
                    "Kreis Ceder",
                    98.0,
                    &[(0, 1), (1, 1), (1, 0)],
                ),
                area("osm-r4", Some("FX-NO"), 2, "Kreis Douglasie", 0.0, &[]),
                area(
                    "osm-r5",
                    Some("FX-SU"),
                    2,
                    "Kreis Eibe",
                    100.0,
                    &[(2, 1), (3, 1), (0, 2), (1, 2), (2, 2), (3, 2)],
                ),
            ],
            ready_made: vec![],
        }
    }

    #[test]
    fn tile_bounds_follow_the_projection() {
        let mut w = fictionia().worlds[0].clone();
        let b = w.tile_bounds((0, 0));
        // Tile (0, 0) starts at the origin and runs east and south.
        assert!((b[2] - 10.5).abs() < 1e-9 && (b[1] - 10.5).abs() < 1e-9);
        assert!(b[0] < 10.5 && b[3] > 10.5);
        assert!(((b[2] - b[0]) * 111_195.0 - 1000.0).abs() < 1.0);
        w.utm = Some(crate::geo::UtmFrame::around(10.5, 10.5));
        let u = w.tile_bounds((0, 0));
        assert!(((u[2] - u[0]) * 111_195.0 - 1000.0).abs() < 15.0, "{u:?}");
        assert!((u[2] - 10.5).abs() < 0.01 && (u[1] - 10.5).abs() < 0.01);
    }

    #[test]
    fn tile_runs_are_canonical_and_answer_positions() {
        let r = TileRuns::from_tiles([(3, 1), (1, 0), (2, 0), (0, 0), (2, 0), (5, 1)]);
        assert_eq!(r.0, vec![[0, 0, 3], [1, 3, 1], [1, 5, 1]]);
        assert_eq!(r.len(), 5);
        assert_eq!(r.position((2, 0)), Some(2));
        assert_eq!(r.position((5, 1)), Some(4));
        assert_eq!(r.position((4, 1)), None);
        let u = r.union(&TileRuns::from_tiles([(4, 1)]));
        assert_eq!(u.0, vec![[0, 0, 3], [1, 3, 3]]);
        assert_eq!(
            u.iter().collect::<Vec<_>>(),
            vec![(0, 0), (1, 0), (2, 0), (3, 1), (4, 1), (5, 1)]
        );
    }

    #[test]
    fn every_dropdown_starts_with_all_and_all_hides_the_levels_below() {
        let idx = fictionia();
        // Fictionia is the only country: folded into the path line, and
        // its states make the first dropdown.
        let c = idx.cascade(None);
        assert_eq!(c.path_line(), "Fictionia");
        assert_eq!(c.dropdowns.len(), 1);
        assert_eq!(c.dropdowns[0].title, "Land");
        assert_eq!(c.dropdowns[0].options[0], Choice::All);
        assert_eq!(c.dropdowns[0].chosen, Choice::All);
        let labels: Vec<String> = c.dropdowns[0].options.iter().map(Choice::label).collect();
        assert_eq!(labels[0], "All");
        assert!(labels[1].starts_with("Nordland"));
        assert!(labels[2].starts_with("Südland"));
        assert_eq!(c.selection.map(|a| a.id.as_str()), Some("FX"));

        // Choosing Nordland opens its districts' dropdown, "All" first;
        // the unbuilt Kreis Douglasie is not offered.
        let c = idx.cascade(Some("FX-NO"));
        assert_eq!(c.dropdowns.len(), 2);
        let d = &c.dropdowns[1];
        assert_eq!(d.title, "Kreis");
        assert_eq!(d.options[0], Choice::All);
        assert_eq!(d.chosen, Choice::All);
        let names: Vec<&str> = d
            .options
            .iter()
            .filter_map(|o| match o {
                Choice::Area(a) => Some(a.name.as_str()),
                Choice::All => None,
            })
            .collect();
        assert_eq!(names, ["Kreis Ahorn", "Kreis Birke", "Kreis Ceder"]);
        assert_eq!(c.path_line(), "Fictionia › Nordland");

        // A district: both dropdowns set, the path to it.
        let c = idx.cascade(Some("osm-r2"));
        assert_eq!(c.dropdowns.len(), 2);
        assert!(matches!(c.dropdowns[1].chosen, Choice::Area(a) if a.id == "osm-r2"));
        assert_eq!(c.path_line(), "Fictionia › Nordland › Kreis Birke");

        // Südland has a single district: folded, no dropdown.
        let c = idx.cascade(Some("FX-SU"));
        assert_eq!(c.dropdowns.len(), 1);
        assert_eq!(c.path_line(), "Fictionia › Südland › Kreis Eibe");
        assert_eq!(c.selection.map(|a| a.id.as_str()), Some("osm-r5"));
    }

    #[test]
    fn all_selects_the_union_below_with_shared_tiles_once() {
        let idx = fictionia();
        // "All" districts of Nordland = Nordland's tiles.
        let all = idx.all_below(Some("FX-NO"));
        assert_eq!(all.tile_count(), 6);
        assert_eq!(all.bytes, 6 * 200_000);
        // Ahorn and Ceder share tile (1, 0): counted once.
        let two = idx.download_set(&["osm-r1", "osm-r3"]);
        assert_eq!(two.tile_count(), 4);
        assert_eq!(two.bytes, 4 * 200_000);
        // "All" countries.
        assert_eq!(idx.all_below(None).tile_count(), 12);
    }

    #[test]
    fn labels_show_the_share_of_partly_built_areas() {
        let idx = fictionia();
        let birke = idx.area("osm-r2").unwrap();
        assert_eq!(birke.label(), "Kreis Birke – 50 % built, 0.4 MB");
        let ceder = idx.area("osm-r3").unwrap();
        assert_eq!(ceder.label(), "Kreis Ceder – 0.6 MB");
        assert_eq!(format_size(160_400_000), "160 MB");
        assert_eq!(format_size(1_520_000_000), "1.5 GB");
        assert_eq!(share_percent(0.004), 1);
        assert_eq!(share_percent(0.949), 94);
        assert_eq!(share_percent(0.999), 100);
    }

    #[test]
    fn names_local_and_english() {
        let mut a = area("ES-CN", Some("ES"), 1, "Canarias", 1.0, &[(0, 0)]);
        a.name_en = Some("Canary Islands".into());
        assert_eq!(a.display_name(), "Canarias (Canary Islands)");
        let mut c = area("DE", None, 0, "Deutschland", 1.0, &[(0, 0)]);
        c.name_en = Some("Germany".into());
        assert_eq!(c.display_name(), "Germany");
        let idx = fictionia();
        assert_eq!(idx.search("sud").len(), 1);
        assert_eq!(idx.search("FICTIONIA")[0].id, "FX");
        assert!(idx.search(" ").is_empty());
    }

    #[test]
    fn areas_at_a_point_deepest_first() {
        let idx = fictionia();
        let at = idx.areas_at(10.5, 10.5);
        assert_eq!(at.first().unwrap().level, 2);
        assert_eq!(at.last().unwrap().id, "FX");
        assert!(idx.areas_at(20.0, 20.0).is_empty());
    }

    #[test]
    fn file_round_trip_plain_deflated_and_signed() {
        let idx = fictionia();
        let json = idx.to_unsigned_json();
        let back = read_index(json.as_bytes()).unwrap();
        assert_eq!(back.index, idx);
        assert!(!back.is_signed());
        let z = deflate_index(&json);
        assert!(z.len() < json.len());
        assert_eq!(read_index(&z).unwrap().index, idx);

        let root = RootKeyPair::from_seed("Test root", [7; 32]);
        let seed = [9; 32];
        let cert = root.certify(
            "test signing",
            SigningKeyPair::public_key_of(seed),
            idx.created_unix_s - 10,
            idx.created_unix_s + 1_000_000,
        );
        let key = SigningKeyPair::new(seed, cert).unwrap();
        let signed = idx.to_signed_json(&key);
        let back = read_index(&deflate_index(&signed)).unwrap();
        assert_eq!(back.index, idx);
        let trust = TrustStore::new([root.public()]);
        back.verify(&trust, idx.created_unix_s + 5).unwrap();
        // Another root does not vouch for it; a changed byte breaks it.
        let other = TrustStore::new([RootKeyPair::from_seed("Other", [8; 32]).public()]);
        assert!(back.verify(&other, idx.created_unix_s).is_err());
        let tampered = signed.replacen("Kreis Birke", "Kreis Birkx", 1);
        let t = read_index(tampered.as_bytes()).unwrap();
        assert!(t.verify(&trust, idx.created_unix_s).is_err());
        assert!(read_index(b"not an index").is_err());
    }

    #[test]
    fn check_refuses_broken_structure() {
        let mut idx = fictionia();
        idx.areas[3].parent = Some("nowhere".into());
        assert!(idx.check().is_err());
        let mut idx = fictionia();
        idx.worlds[0].tile_bytes.pop();
        assert!(idx.check().is_err());
        let mut idx = fictionia();
        idx.areas.push(idx.areas[1].clone());
        assert!(idx.check().is_err());
    }

    #[test]
    fn the_level_table_parses() {
        let t = AreaLevels::parse(include_str!("../../../assets/area-levels.toml")).unwrap();
        let de = t.country("DE").unwrap();
        let levels: Vec<u8> = de.levels.iter().map(|l| l.admin_level).collect();
        assert_eq!(levels, [4, 5, 6]);
        let es = t.country("ES").unwrap();
        assert_eq!(es.levels.last().unwrap().place.as_deref(), Some("island"));
        assert_eq!(
            es.levels.last().unwrap().only_in,
            Some(vec!["ES-CN".to_string()])
        );
        assert!(t.country("LI").unwrap().levels.is_empty());
        assert!(t.country("AD").unwrap().levels.is_empty());
        assert!(
            t.ready
                .iter()
                .any(|r| r.name_en.as_deref() == Some("Black Forest"))
        );
        assert!(AreaLevels::parse("[[country]]\niso = \"de\"\nname_en = \"x\"\n").is_err());
        assert!(
            AreaLevels::parse(
                "[[country]]\niso = \"DE\"\nname_en = \"x\"\nlevels = [{ admin_level = 6, name = \"a\" }, { admin_level = 4, name = \"b\" }]\n"
            )
            .is_err()
        );
    }
}
