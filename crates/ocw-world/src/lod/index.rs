//! The pyramid's index of a version, `lod.json` (spec 4.7.4 S-3b): its
//! tiles with path, size, SHA-256 and where they came from, and the
//! licences of the sources. It sits beside the grid's `grid.json` (or
//! beside a package file, in its folder) and lists only pyramid files, so it is
//! independent of where a level-0 tile's parts live (Q11). Unsigned like
//! the grid's index until S-3c's root and block manifests list it.

use serde::{Deserialize, Serialize};

use super::{Level, LodName, tiles_within};
use crate::geo::UtmZone;
use crate::manifest::Sha256Hash;

/// The index's file name.
pub const LOD_INDEX_FILE: &str = "lod.json";
/// Its format number.
pub const LOD_INDEX_FORMAT: u32 = 1;

/// One source's licence (every third-party asset has its entry, 13).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LodLicence {
    /// What it is ("ESA WorldCover 10 m 2021 v200").
    pub name: String,
    /// Its licence ("CC BY 4.0", "public domain", "ODbL").
    pub licence: String,
    /// The notice to show.
    pub attribution: String,
    /// Where it came from.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub url: String,
}

/// One tile of the index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LodEntry {
    /// "L1/32N/456/5424".
    pub name: String,
    pub path: String,
    pub size: u64,
    pub sha256: Sha256Hash,
    /// "level0", "dem" or "level0+dem".
    pub from: String,
    /// Sea in the tile.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sea: bool,
}

/// `lod.json` (and, by its entries, the far view's part of the square
/// manifests). Unknown fields are ignored here, in [`LodEntry`] and in
/// [`LodLicence`] since spec 4.7.5 E4a: a tile is checked by its size and
/// SHA-256, and a field an older app must not ignore (a licence term it
/// has to show) comes with `min_app` ([`crate::grid::format`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LodIndex {
    pub format: u32,
    /// The world version (or the build's name).
    pub version: String,
    /// What it was built from ("blackforest + SRTM + ESA WorldCover").
    pub source: String,
    pub licences: Vec<LodLicence>,
    pub tiles: Vec<LodEntry>,
}

impl Default for LodIndex {
    fn default() -> Self {
        Self {
            format: LOD_INDEX_FORMAT,
            version: String::new(),
            source: String::new(),
            licences: Vec::new(),
            tiles: Vec::new(),
        }
    }
}

impl LodIndex {
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("index serialises")
    }

    pub fn from_json(s: &str) -> Result<Self, String> {
        // A newer app's index says so first (spec 4.7.5 E4a).
        crate::grid::format::check_json_min_app(s, LOD_INDEX_FILE).map_err(String::from)?;
        let ix: LodIndex = serde_json::from_str(s).map_err(|e| format!("lod.json: {e}"))?;
        if ix.format != LOD_INDEX_FORMAT {
            return Err(crate::grid::format::NeedsUpdate::newer(format!(
                "lod.json: format {} (this app reads {LOD_INDEX_FORMAT})",
                ix.format
            ))
            .into());
        }
        for t in &ix.tiles {
            let n = LodName::parse(&t.name)
                .ok_or_else(|| format!("lod.json: bad tile name {:?}", t.name))?;
            if n.path() != t.path {
                return Err(format!(
                    "lod.json: {} at {:?}, not {:?}",
                    t.name,
                    t.path,
                    n.path()
                ));
            }
        }
        Ok(ix)
    }

    /// The entry of `name`.
    pub fn entry(&self, name: &LodName) -> Option<&LodEntry> {
        let s = name.name();
        self.tiles.iter().find(|t| t.name == s)
    }

    /// The zones it has tiles in.
    pub fn zones(&self) -> Vec<UtmZone> {
        let mut z: Vec<UtmZone> = self
            .tiles
            .iter()
            .filter_map(|t| LodName::parse(&t.name).map(|n| n.zone))
            .collect();
        z.sort();
        z.dedup();
        z
    }

    /// The far view around a point (lat, lon): the index's L1, L2 and L3
    /// tiles within `radii` (m, per level; 0: none of that level) in the
    /// point's zone and every other zone of the index, coarse levels first
    /// (the far view is fetched first, spec 4.7.4 *Prefetch*), each level
    /// nearest first.
    pub fn around(&self, lat: f64, lon: f64, radii: [f64; 3]) -> Vec<&LodEntry> {
        let mut out = Vec::new();
        for level in [Level::L3, Level::L2, Level::L1] {
            let r = radii[level.index()];
            if r <= 0.0 {
                continue;
            }
            for zone in self.zones() {
                let (e, n) = zone.forward(lat, lon);
                for t in tiles_within(level, zone, e, n, r) {
                    if let Some(x) = self.entry(&t) {
                        out.push(x);
                    }
                }
            }
        }
        out
    }

    /// The tiles a region download keeps (spec 4.7.4 *What a region
    /// download holds* (3)): the tiles of each level within `radii` (m,
    /// per level) of any of `points` (lat, lon: the area's tiles), each
    /// once.
    pub fn for_region(&self, points: &[(f64, f64)], radii: [f64; 3]) -> Vec<&LodEntry> {
        let mut names = std::collections::BTreeSet::new();
        for zone in self.zones() {
            for &(lat, lon) in points {
                let (e, n) = zone.forward(lat, lon);
                for level in Level::ALL {
                    let r = radii[level.index()];
                    if r > 0.0 {
                        names.extend(tiles_within(level, zone, e, n, r));
                    }
                }
            }
        }
        names.iter().filter_map(|n| self.entry(n)).collect()
    }
}

/// The radii (m) of L1, L2 and L3 a device fetches for a render distance
/// (`None`: unlimited, 400 km; spec 4.7.4 Q12): [`super::Reach::fetch`]'s
/// reaches.
pub fn fetch_radii(view_m: Option<f64>) -> [f64; 3] {
    let r = super::Reach::fetch(view_m);
    [r.l1_m, r.l2_m, r.l3_m]
}

/// The licence entries of the sources the world builder reads.
pub fn licence_level0() -> LodLicence {
    LodLicence {
        name:
            "the world's level-0 tiles (OpenStreetMap land use, the DTMs and imagery of its build)"
                .into(),
        licence: "ODbL (land use); the build's own source licences".into(),
        attribution: "© OpenStreetMap contributors".into(),
        url: String::new(),
    }
}

pub fn licence_srtm() -> LodLicence {
    LodLicence {
        name: "SRTM 1 arc-second (void-filled, AWS Terrain Tiles / skadi)".into(),
        licence: "public domain (NASA / USGS)".into(),
        attribution: "SRTM: NASA / USGS; Terrain Tiles on AWS".into(),
        url: "https://registry.opendata.aws/terrain-tiles/".into(),
    }
}

pub fn licence_worldcover() -> LodLicence {
    LodLicence {
        name: "ESA WorldCover 10 m 2021 v200".into(),
        licence: "CC BY 4.0".into(),
        attribution: "© ESA WorldCover project 2021 / Contains modified Copernicus Sentinel data (2021) processed by ESA WorldCover consortium".into(),
        url: "https://esa-worldcover.org".into(),
    }
}
