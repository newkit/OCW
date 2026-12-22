//! The earth root (spec 4.7.5 *The earth root (E4)*, *E4b – built*): one
//! signed `earth/root.json` for every built region, a Merkle tree of two
//! levels above today's square manifests:
//!
//! - **the root** ([`EarthRoot`], signed under [`EARTH_CONTEXT`]) lists the
//!   **super-squares** – one per UTM zone × 8° latitude band ([`SuperKey`])
//!   – by size and SHA-256, and carries the earth version
//!   (`YYYY.MM.DD.N`, monotonic: [`EarthVersion`]), the previous version,
//!   the far view's licences and the regions merged into it;
//! - **a super-square** ([`SuperSquare`], `supers/<sha256>.json`) lists the
//!   64 km **square manifests** of its zone and band by size and SHA-256
//!   (the same [`ManifestRef`] a per-region root lists);
//! - **a square manifest** ([`BlockManifest`], `manifests/<sha256>.json`)
//!   is today's, with the earth's fields: the **border vertices** (the
//!   border contracts its blocks set: [`BorderVertex`]), the **coverage
//!   bitmap** (2 bits per tile: [`CoverageBitmap`]), the **`built` stamp**
//!   ([`BuiltStamp`]) and its **name files**. Such a manifest needs
//!   [`super::format::LENIENT_INDEXES`] – `min_app` 0.2.15 – which is why
//!   the per-region roots (without these fields) stay beside the earth
//!   root until 0.2.15.
//!
//! The version's identity is its version plus the SHA-256 of the root
//! file. Super-squares and square manifests hold no version: an unchanged
//! one keeps its bytes, file and hash in the next version.
//!
//! **Reading** ([`open_earth`], [`OpenedEarth::super_square`],
//! [`OpenedEarth::manifest`]): the signature over the exact signed bytes,
//! every super-square and manifest by its size and SHA-256 before it is
//! parsed, `min_app` before the rest of each file. Unknown fields are
//! ignored everywhere (E4a) and still covered by the signature or hash.
//!
//! **Merging** ([`merge`]): a region's freshly built squares go into the
//! earth; only those squares, their super-squares and the root are
//! written. A region **owns the 8 km blocks it built** (its graph blocks'
//! and level-0 tiles' blocks, [`Footprint`]): in a square another region
//! shares, the entries inside the region's footprint are replaced, the
//! rest kept; far-view tiles and name files are replaced by name.
//!
//! **Files:** every file a square manifest lists is stored in the earth
//! folder by content, `objects/<first two hex>/<sha256>` (as on the files
//! site); its `path` stays as written (the name a version's tree serves
//! it under). The writer, the lock and the signing key live in the
//! world-builder (`world-builder earth merge`, on marge only).
//!
//! Pure and wasm-safe: the files come from the caller.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use super::format::{self, NeedsUpdate};
use super::root::{
    BlockManifest, ManifestRef, NamesRef, ROOT_FORMAT, RootError, Square, check_manifest,
    check_path,
};
use super::{GridBlock, GridTile};
use crate::coverage::{Coverage, CoverageState, RootCoverage};
use crate::geo::UtmZone;
use crate::lod::index::{LodEntry, LodLicence};
use crate::manifest::{
    Sha256Hash, SignedDocument, SigningKeyPair, TrustStatus, TrustStore, UnsignedPolicy,
    VerifyError, apply_policy, sha256,
};

/// The context string of the earth root's signature.
pub const EARTH_CONTEXT: &[u8] = b"OCW earth root v1\0";
/// The earth's folder on the files site and on marge.
pub const EARTH_DIR: &str = "earth";
/// The newest signed earth root in the earth folder.
pub const EARTH_ROOT_FILE: &str = "root.json";
/// The newest earth version's text beside it.
pub const EARTH_LATEST_FILE: &str = "latest";
/// Every signed earth root by version (`versions/<version>.json`): what a
/// ride pins (W7) stays readable after the next merge.
pub const VERSIONS_DIR: &str = "versions";
/// The super-squares (`supers/<sha256>.json`).
pub const SUPERS_DIR: &str = "supers";
/// The square manifests (`manifests/<sha256>.json`).
pub const MANIFESTS_DIR: &str = super::root::MANIFESTS_DIR;
/// The listed files by content (`objects/AA/<sha256>`).
pub const OBJECTS_DIR: &str = "objects";
/// The format this reader writes and reads.
pub const EARTH_FORMAT: u32 = 1;
/// A super-square's latitude band (degrees).
pub const BAND_DEG: i32 = 8;
/// Largest earth root accepted (about 1,200 super-squares of ~150 bytes,
/// plus the regions).
pub const MAX_EARTH_ROOT_BYTES: usize = 4 << 20;
/// Largest super-square accepted (a zone's band holds at most about 150
/// squares of land).
pub const MAX_SUPER_BYTES: usize = 4 << 20;

/// Where a file a square manifest lists is stored in the earth folder.
pub fn object_path(sha: &Sha256Hash) -> String {
    let h = sha.to_string();
    format!("{OBJECTS_DIR}/{}/{h}", &h[..2])
}

// --- the version ---------------------------------------------------------------

/// An earth version: the UTC day of its merge and a running number of that
/// day ("2026.12.21.3"); every merge's version is above the one before.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EarthVersion {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub n: u32,
}

impl EarthVersion {
    pub fn parse(s: &str) -> Option<Self> {
        let mut it = s.split('.');
        let num = |p: Option<&str>| -> Option<u32> {
            let p = p?;
            (!p.is_empty() && p.len() <= 6 && p.bytes().all(|b| b.is_ascii_digit()))
                .then(|| p.parse().ok())?
        };
        let year = num(it.next())?;
        let month = num(it.next())?;
        let day = num(it.next())?;
        let n = num(it.next())?;
        (it.next().is_none()
            && (1..=12).contains(&month)
            && (1..=31).contains(&day)
            && n >= 1
            && year >= 1970)
            .then_some(Self {
                year: year as i32,
                month,
                day,
                n,
            })
    }

    /// The version after `prev` for a merge at `unix_s`: that UTC day's
    /// first, or – the same day, or a clock behind `prev` – `prev`'s next.
    pub fn next(prev: Option<Self>, unix_s: i64) -> Self {
        let (year, month, day) = civil_from_unix(unix_s);
        let today = Self {
            year,
            month,
            day,
            n: 1,
        };
        match prev {
            Some(p) if (p.year, p.month, p.day) >= (year, month, day) => Self { n: p.n + 1, ..p },
            _ => today,
        }
    }
}

impl fmt::Display for EarthVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:04}.{:02}.{:02}.{}",
            self.year, self.month, self.day, self.n
        )
    }
}

/// (year, month, day) of a Unix time, UTC (H. Hinnant's days-to-civil).
fn civil_from_unix(unix_s: i64) -> (i32, u32, u32) {
    let z = unix_s.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = (yoe + era * 400 + i64::from(m <= 2)) as i32;
    (y, m, d)
}

// --- super-squares ---------------------------------------------------------------

/// A super-square: a UTM zone × an 8° latitude band (the band of each
/// square's centre; the polar bands of UTM, 72° – 84°, are one).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SuperKey {
    pub zone: UtmZone,
    /// The band's southern edge (degrees, a multiple of [`BAND_DEG`],
    /// -80 … 72).
    pub band: i32,
}

impl SuperKey {
    fn centre_lat(sq: &Square) -> f64 {
        let half = f64::from(super::root::SQUARE_KM) * 500.0;
        let (lat, _) = sq.zone.inverse(
            f64::from(sq.e_km) * 1000.0 + half,
            f64::from(sq.n_km) * 1000.0 + half,
        );
        lat
    }

    fn band_of(lat: f64) -> i32 {
        ((lat / f64::from(BAND_DEG)).floor() as i32 * BAND_DEG).clamp(-80, 72)
    }

    /// The super-square of `sq`.
    pub fn of_square(sq: &Square) -> Self {
        Self {
            zone: sq.zone,
            band: Self::band_of(Self::centre_lat(sq)),
        }
    }

    /// Whether `sq` lies in this super-square. A reader on another
    /// platform may compute the centre's latitude a few ulps apart, so a
    /// square within 1e-6° of the band's edge counts for either band.
    pub fn holds(&self, sq: &Square) -> bool {
        if sq.zone != self.zone {
            return false;
        }
        let lat = Self::centre_lat(sq);
        let eps = 1e-6;
        let south = if self.band <= -80 {
            f64::NEG_INFINITY
        } else {
            f64::from(self.band) - eps
        };
        let north = if self.band >= 72 {
            f64::INFINITY
        } else {
            f64::from(self.band + BAND_DEG) + eps
        };
        (south..north).contains(&lat)
    }

    /// "32N/48".
    pub fn name(&self) -> String {
        format!("{}/{}", self.zone.label(), self.band)
    }

    pub fn parse(s: &str) -> Option<Self> {
        let (z, b) = s.split_once('/')?;
        let zone = UtmZone::parse(z)?;
        let band: i32 = b.parse().ok()?;
        (zone.label() == z && band % BAND_DEG == 0 && (-80..=72).contains(&band))
            .then_some(Self { zone, band })
    }
}

/// A super-square in the earth root. Unknown fields are ignored (signed
/// with the root).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SuperRef {
    /// "32N/48".
    pub key: String,
    /// Relative to the earth folder (`supers/<sha256>.json`).
    pub path: String,
    pub size: u64,
    pub sha256: Sha256Hash,
    /// How many square manifests it lists, and the bytes of their files
    /// (logs, download sizes).
    #[serde(default)]
    pub squares: u32,
    #[serde(default)]
    pub bytes: u64,
}

/// A super-square's file: its square manifests. Unknown fields are
/// ignored (checked by size and SHA-256 in the signed root first).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SuperSquare {
    pub format: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_app: Option<String>,
    /// "32N/48".
    pub key: String,
    /// Sorted by square.
    pub squares: Vec<ManifestRef>,
}

impl SuperSquare {
    /// Its bytes as stored (compact JSON: the same content, the same hash).
    pub fn to_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("serialisable")
    }
}

// --- the square manifests' new fields ---------------------------------------------

/// A border vertex of a square manifest (spec 4.7.5 *The border
/// contract*): a vertex on an 8 km block line, the height its setter
/// block solved and the grade of that block's road arriving there, which
/// a neighbour built later holds (no step, no kink).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BorderVertex {
    /// The vertex key (16 hex digits).
    pub key: String,
    /// Absolute UTM easting and northing (mm) of the setter's zone.
    pub e_mm: i64,
    pub n_mm: i64,
    /// Height (mm).
    pub h_mm: i64,
    /// Grade of the setter's road towards the vertex (rise per metre ×
    /// 10⁶); absent where a side has more than one road there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grade_e6: Option<i64>,
    /// The block that set it ("32N/456/5400/8").
    pub block: String,
}

/// The header of a block's border contract file (the world-builder's
/// `--contracts DIR`: `DIR/<zone>/<e>_<n>_<side>.contracts`).
pub const CONTRACTS_HEADER: &str = "ocw-border-contracts 1";

/// The border vertices of one block's contract file: the header, a
/// `block NAME` line, then `c KEY E_MM N_MM H_MM GRADE_E6|-` lines.
pub fn parse_contracts(text: &str) -> Result<Vec<BorderVertex>, String> {
    let mut it = text.lines();
    if it.next().map(str::trim) != Some(CONTRACTS_HEADER) {
        return Err("not a border contract file".into());
    }
    let block = it
        .next()
        .and_then(|l| l.trim().strip_prefix("block "))
        .filter(|n| GridBlock::parse(n).is_some())
        .ok_or("no block line")?
        .to_string();
    let mut out = Vec::new();
    for l in it {
        let f: Vec<&str> = l.split_whitespace().collect();
        if f.is_empty() {
            continue;
        }
        if f.len() != 6 || f[0] != "c" || f[1].len() != 16 {
            return Err(format!("bad line {l:?}"));
        }
        let num = |s: &str| s.parse::<i64>().map_err(|e| format!("{l:?}: {e}"));
        u64::from_str_radix(f[1], 16).map_err(|e| format!("{l:?}: {e}"))?;
        out.push(BorderVertex {
            key: f[1].to_ascii_lowercase(),
            e_mm: num(f[2])?,
            n_mm: num(f[3])?,
            h_mm: num(f[4])?,
            grade_e6: if f[5] == "-" { None } else { Some(num(f[5])?) },
            block: block.clone(),
        });
    }
    Ok(out)
}

/// What a square was built from (for *About this place* and debugging).
/// Unknown fields are ignored.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BuiltStamp {
    /// The OSM extract's date ("2026-12-14").
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub osm: String,
    /// The elevation sources ("DGM1 BW + GLO-30").
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub dem: String,
    /// The world-builder's version.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub builder: String,
    /// The region and its version that last wrote the square.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub region: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub region_version: String,
}

/// Tiles per side of a square.
const SQ: i32 = super::root::SQUARE_KM;
/// Bytes of a coverage bitmap (4,096 tiles × 2 bits).
pub const COVERAGE_BYTES: usize = (SQ * SQ / 4) as usize;

/// A square's coverage bitmap: the state of each of its 4,096 tiles in 2
/// bits ([`crate::coverage::CoverageState::bits`]: 0 unknown, 1 sea,
/// 2 far-only, 3 built). Tile `(e, n)` (km from the square's south-west
/// corner) is number `n · 64 + e`; tile `i` is in byte `i / 4`, bits
/// `2 · (i % 4)` and up. Written as 2,048 lower-case hex digits.
#[derive(Clone, PartialEq, Eq)]
pub struct CoverageBitmap(pub [u8; COVERAGE_BYTES]);

impl fmt::Debug for CoverageBitmap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let built = (0..SQ * SQ).filter(|&i| self.get_index(i) == 3).count();
        write!(f, "CoverageBitmap({built} built)")
    }
}

impl CoverageBitmap {
    fn get_index(&self, i: i32) -> u8 {
        (self.0[(i / 4) as usize] >> (2 * (i % 4))) & 3
    }

    /// The state bits of tile `(e, n)` of the square (km from its corner).
    pub fn get(&self, e: i32, n: i32) -> u8 {
        self.get_index(n * SQ + e)
    }

    pub fn set(&mut self, e: i32, n: i32, bits: u8) {
        let i = n * SQ + e;
        let b = &mut self.0[(i / 4) as usize];
        let s = 2 * (i % 4);
        *b = (*b & !(3 << s)) | ((bits & 3) << s);
    }

    /// The coverage of a square from its manifest: its level-0 tiles are
    /// built, the far view's tiles over the rest far-only or sea.
    pub fn of_manifest(m: &BlockManifest) -> Result<Self, String> {
        let sq = Square::parse(&m.square).ok_or("not a square")?;
        let cov = RootCoverage::of_tiles(m.tiles.iter().filter_map(|t| GridTile::parse(&t.name)))
            .with_far_view(&m.lod);
        let mut out = Self([0; COVERAGE_BYTES]);
        for n in 0..SQ {
            for e in 0..SQ {
                let t = GridTile {
                    zone: sq.zone,
                    e_km: sq.e_km + e,
                    n_km: sq.n_km + n,
                };
                out.set(e, n, cov.state(t).bits());
            }
        }
        Ok(out)
    }

    pub fn to_hex(&self) -> String {
        let mut s = String::with_capacity(COVERAGE_BYTES * 2);
        for b in self.0 {
            s.push_str(&format!("{b:02x}"));
        }
        s
    }

    pub fn from_hex(s: &str) -> Result<Self, String> {
        if s.len() != COVERAGE_BYTES * 2 || !s.is_ascii() {
            return Err(format!(
                "a coverage bitmap has {} hex digits",
                COVERAGE_BYTES * 2
            ));
        }
        let mut out = [0u8; COVERAGE_BYTES];
        for (i, b) in out.iter_mut().enumerate() {
            *b = u8::from_str_radix(&s[2 * i..2 * i + 2], 16)
                .map_err(|_| "coverage: not hex".to_string())?;
        }
        Ok(Self(out))
    }
}

// --- the root -----------------------------------------------------------------------

/// The version before, named in the root (a chain for audits).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EarthPrevious {
    pub version: String,
    pub sha256: Sha256Hash,
}

/// A region merged into the earth: which of its builds, and its squares.
/// Unknown fields are ignored.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EarthRegion {
    /// "black-forest-north".
    pub name: String,
    /// Its name for people ("Black Forest (north, Karlsruhe)"; spec 4.7.5
    /// *E4e – built*): what a ride there is called.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// Its per-region root's version and SHA-256.
    pub version: String,
    pub root_sha256: Sha256Hash,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    /// The squares it wrote ("32N/448/5376/64"), sorted.
    pub squares: Vec<String>,
    /// Those of its squares that hold its graph blocks or level-0 tiles
    /// (the others only carry its far view, which reaches hundreds of
    /// kilometres into other regions), sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub built: Vec<String>,
    /// The routes its graph blocks carry (its per-region root's lists;
    /// each names the block it starts in, so its zone too).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub routes: Vec<super::routes::ZoneRoute>,
    /// The earth version that merged it.
    pub merged_in: String,
}

impl EarthRegion {
    /// Whether it built something in the square named `square`.
    pub fn built_in(&self, square: &str) -> bool {
        self.built.iter().any(|s| s == square)
    }

    /// What people call it: its title, else its name.
    pub fn label(&self) -> &str {
        if self.title.is_empty() {
            &self.name
        } else {
            &self.title
        }
    }
}

/// The earth root (the signed JSON of `earth/root.json`). Unknown fields
/// are ignored; the signature covers them (checked over the raw signed
/// bytes).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EarthRoot {
    pub format: u32,
    /// The oldest app that reads it (E4a; [`format::EARTH_ROOT`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_app: Option<String>,
    /// "2026.12.21.3" ([`EarthVersion`]).
    pub version: String,
    /// When it was signed (the key's validity is checked at it).
    pub created_unix_s: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<EarthPrevious>,
    /// Sorted by key.
    pub supers: Vec<SuperRef>,
    /// The far view's sources' licences (of every region), by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub licences: Vec<LodLicence>,
    /// The regions merged into it, by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub regions: Vec<EarthRegion>,
}

impl EarthRoot {
    /// The region that built something in the square named `square` (the
    /// first by name where two share it).
    pub fn region_in(&self, square: &str) -> Option<&EarthRegion> {
        self.regions.iter().find(|r| r.built_in(square))
    }

    /// The region at latitude / longitude: the one that built something in
    /// the square there, else the one whose built square is nearest, within
    /// [`AROUND_REACH_M`] (a start may lie a little off the built land).
    pub fn region_near(&self, lat: f64, lon: f64) -> Option<&EarthRegion> {
        let here = squares_around(lat, lon, 1.0);
        let away = |s: &str| {
            let q = Square::parse(s)?;
            Some(if here.contains(&q) {
                0.0
            } else {
                distance_m(square_middle(&q), (lat, lon))
            })
        };
        let side = f64::from(super::root::SQUARE_KM) * 1000.0;
        self.regions
            .iter()
            .filter_map(|r| {
                let d = r.built.iter().filter_map(|s| away(s));
                Some((d.min_by(f64::total_cmp)?, r))
            })
            .filter(|(d, _)| *d <= AROUND_REACH_M + side * 0.71)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, r)| r)
    }

    /// The super-squares whose squares may carry far-view tiles within
    /// `reach_m` of latitude / longitude (spec 4.7.5 *E4e – built*). A
    /// region's far view stays in its own zone's grid hundreds of
    /// kilometres past the zone's edges, so a zone counts with
    /// [`FAR_ZONE_MARGIN_DEG`] on either side.
    pub fn far_supers(&self, lat: f64, lon: f64, reach_m: f64) -> Vec<&SuperRef> {
        let dlat = reach_m / 111_000.0;
        let dlon = dlat / lat.to_radians().cos().abs().max(0.1);
        self.supers
            .iter()
            .filter(|s| {
                SuperKey::parse(&s.key).is_some_and(|k| {
                    let south = f64::from(k.band) - 1.0;
                    let mid = f64::from(k.zone.number) * 6.0 - 183.0;
                    let off = ((lon - mid + 540.0).rem_euclid(360.0) - 180.0).abs();
                    lat + dlat >= south
                        && lat - dlat <= south + f64::from(BAND_DEG) + 2.0
                        && off <= 3.0 + FAR_ZONE_MARGIN_DEG + dlon
                })
            })
            .collect()
    }

    /// The super-square of `sq`'s reference, if the earth has it.
    pub fn super_of(&self, sq: &Square) -> Option<&SuperRef> {
        let key = SuperKey::of_square(sq).name();
        self.supers.iter().find(|s| s.key == key)
    }
}

/// `earth/root.json` signed by `key`.
pub fn to_signed_json(root: &EarthRoot, key: &SigningKeyPair) -> String {
    let doc = key.sign_document(EARTH_CONTEXT, root);
    serde_json::to_string_pretty(&doc).expect("serialisable") + "\n"
}

/// `earth/root.json` unsigned (tests and local trials only: loads with the
/// unsigned switch).
pub fn to_unsigned_json(root: &EarthRoot) -> String {
    let raw = serde_json::to_string_pretty(root).expect("serialisable");
    format!("{{\"signed\":{raw}}}\n")
}

#[derive(Deserialize)]
struct Probe<'a> {
    #[serde(borrow)]
    signed: &'a RawValue,
    #[serde(default)]
    signature: Option<serde_json::Value>,
}

/// An earth root read and checked: its content, the SHA-256 of its file
/// (with the version, its identity: what a ride pins) and who signed it.
#[derive(Debug, Clone)]
pub struct OpenedEarth {
    pub root: EarthRoot,
    pub sha256: Sha256Hash,
    pub trust: TrustStatus,
}

/// Reads `earth/root.json`: `min_app` first, then the format, the content
/// and the signature over the exact signed bytes, against `trust` at
/// `now_unix_s` (trust failures pass with a warning only under
/// [`UnsignedPolicy::Warn`]).
pub fn open_earth(
    bytes: &[u8],
    trust: &TrustStore,
    now_unix_s: i64,
    policy: UnsignedPolicy,
) -> Result<OpenedEarth, RootError> {
    let bad = |e: String| RootError::Malformed(e);
    if bytes.len() > MAX_EARTH_ROOT_BYTES {
        return Err(bad(format!(
            "larger than {} MB",
            MAX_EARTH_ROOT_BYTES >> 20
        )));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| bad("not UTF-8".into()))?;
    let probe: Probe = serde_json::from_str(text).map_err(|e| bad(e.to_string()))?;
    format::check_json_min_app(probe.signed.get(), "earth/root.json")
        .map_err(RootError::NeedsUpdate)?;
    let fmt = serde_json::from_str::<serde_json::Value>(probe.signed.get())
        .ok()
        .and_then(|v| v.get("format")?.as_u64());
    if let Some(f) = fmt
        && f != u64::from(EARTH_FORMAT)
    {
        return Err(RootError::NeedsUpdate(NeedsUpdate::newer(format!(
            "earth/root.json: format {f}"
        ))));
    }
    let root: EarthRoot =
        serde_json::from_str(probe.signed.get()).map_err(|e| bad(e.to_string()))?;
    check_root(&root).map_err(bad)?;
    let checked = match probe.signature {
        None => Err(VerifyError::Unsigned),
        Some(_) => {
            let doc: SignedDocument =
                serde_json::from_str(text).map_err(|e| bad(format!("signature: {e}")))?;
            doc.verify_signer(trust, EARTH_CONTEXT, root.created_unix_s, now_unix_s)
        }
    };
    let trust = apply_policy(checked, policy).map_err(RootError::Verify)?;
    Ok(OpenedEarth {
        root,
        sha256: sha256(bytes),
        trust,
    })
}

fn check_root(r: &EarthRoot) -> Result<(), String> {
    if r.format != EARTH_FORMAT {
        return Err(format!("format {} is not supported", r.format));
    }
    EarthVersion::parse(&r.version)
        .ok_or_else(|| format!("{:?}: not an earth version", r.version))?;
    if let Some(p) = &r.previous {
        let (a, b) = (
            EarthVersion::parse(&p.version).ok_or("previous: not an earth version")?,
            EarthVersion::parse(&r.version).expect("checked"),
        );
        if a >= b {
            return Err(format!(
                "version {} is not above the previous {}",
                r.version, p.version
            ));
        }
    }
    let mut seen = BTreeSet::new();
    for s in &r.supers {
        check_path(&s.path)?;
        SuperKey::parse(&s.key).ok_or_else(|| format!("{}: not a super-square", s.key))?;
        if !seen.insert(s.key.as_str()) {
            return Err(format!("super-square {} twice", s.key));
        }
    }
    let mut names = BTreeSet::new();
    for g in &r.regions {
        if !names.insert(g.name.as_str()) {
            return Err(format!("region {} twice", g.name));
        }
    }
    Ok(())
}

/// A super-square `r` from its bytes: refused unless its size and SHA-256
/// are `r`'s, its `min_app` this app's or older, and each square it lists
/// lies in its zone and band, once.
pub fn check_super(r: &SuperRef, bytes: &[u8]) -> Result<SuperSquare, String> {
    if bytes.len() > MAX_SUPER_BYTES || bytes.len() as u64 != r.size || sha256(bytes) != r.sha256 {
        return Err(format!(
            "{}: does not match its SHA-256 in the earth root",
            r.path
        ));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| format!("{}: not UTF-8", r.path))?;
    format::check_json_min_app(text, &r.path).map_err(String::from)?;
    let s: SuperSquare = serde_json::from_str(text).map_err(|e| format!("{}: {e}", r.path))?;
    if s.format != EARTH_FORMAT {
        return Err(NeedsUpdate::newer(format!("{}: format {}", r.path, s.format)).into());
    }
    if s.key != r.key {
        return Err(format!(
            "{}: the super-square {}, not {}",
            r.path, s.key, r.key
        ));
    }
    let key = SuperKey::parse(&s.key).ok_or("not a super-square")?;
    let mut seen = BTreeSet::new();
    for m in &s.squares {
        check_path(&m.path)?;
        let sq = Square::parse(&m.square).ok_or_else(|| format!("{}: not a square", m.square))?;
        if !key.holds(&sq) {
            return Err(format!(
                "{}: square {} lies outside super-square {}",
                r.path, m.square, s.key
            ));
        }
        if !seen.insert(m.square.as_str()) {
            return Err(format!("{}: square {} twice", r.path, m.square));
        }
    }
    Ok(s)
}

impl OpenedEarth {
    /// The super-square `r` of this root from its bytes ([`check_super`]).
    pub fn super_square(&self, r: &SuperRef, bytes: &[u8]) -> Result<SuperSquare, String> {
        check_super(r, bytes)
    }

    /// A square manifest a checked super-square lists, from its bytes: its
    /// size and SHA-256, `min_app`, the files in its square, and a
    /// coverage bitmap that parses.
    pub fn manifest(&self, r: &ManifestRef, bytes: &[u8]) -> Result<BlockManifest, String> {
        let m = check_manifest(r, bytes)?;
        if let Some(c) = &m.coverage {
            CoverageBitmap::from_hex(c).map_err(|e| format!("{}: {e}", r.path))?;
        }
        Ok(m)
    }
}

// --- reading around a ride (E4c) ---------------------------------------------------

/// How far around a ride's start the apps read the earth's square
/// manifests in any case (spec 4.7.5 *E4c – built*): the squares this
/// reach touches, across zone seams and band edges.
pub const AROUND_REACH_M: f64 = 48_000.0;
/// How far the built land that hangs together with the start's is read
/// ([`squares_connected`]; spec 4.7.5 *E4e – built*).
pub const CONNECTED_REACH_M: f64 = 160_000.0;

/// How far past its zone's edges a region's far view may reach in its own
/// zone's grid (degrees of longitude; 400 km at 55° N).
pub const FAR_ZONE_MARGIN_DEG: f64 = 6.5;

/// Whether any of `sq` lies within `reach_m` of latitude / longitude
/// (generous by a few kilometres: the square's middle and its half
/// diagonal).
pub fn square_within(sq: &Square, lat: f64, lon: f64, reach_m: f64) -> bool {
    let side = f64::from(super::root::SQUARE_KM) * 1000.0;
    distance_m(square_middle(sq), (lat, lon)) <= reach_m + side * 0.75
}

fn square_middle(s: &Square) -> (f64, f64) {
    let half = f64::from(super::root::SQUARE_KM) * 500.0;
    s.zone.inverse(
        f64::from(s.e_km) * 1000.0 + half,
        f64::from(s.n_km) * 1000.0 + half,
    )
}

/// The distance of two places (degrees) on the sphere (m).
fn distance_m(a: (f64, f64), b: (f64, f64)) -> f64 {
    let (la, lb) = (a.0.to_radians(), b.0.to_radians());
    let dlon = (b.1 - a.1).to_radians();
    let h = ((lb - la) / 2.0).sin().powi(2) + la.cos() * lb.cos() * (dlon / 2.0).sin().powi(2);
    2.0 * 6_371_000.0 * h.sqrt().min(1.0).asin()
}

/// The squares a ride from latitude / longitude reads: those within
/// [`AROUND_REACH_M`], and of `built` (the squares with road blocks within
/// [`CONNECTED_REACH_M`]) all that hang together with them square by
/// square – so a ride across a region never reaches the end of what it
/// read while the region goes on, and a region of its own 100 km away
/// costs nothing. Across a zone seam squares hang together when their
/// middles are no further apart than two diagonal neighbours'.
pub fn squares_connected(lat: f64, lon: f64, built: &BTreeSet<Square>) -> BTreeSet<Square> {
    let mut out = squares_around(lat, lon, AROUND_REACH_M);
    let side = f64::from(super::root::SQUARE_KM) * 1000.0;
    let near = |a, b| distance_m(a, b) < side * 1.45;
    let mut open: Vec<(f64, f64)> = built.intersection(&out).map(square_middle).collect();
    let mut left: Vec<(Square, (f64, f64))> = built
        .difference(&out)
        .map(|s| (*s, square_middle(s)))
        .collect();
    while let Some(at) = open.pop() {
        left.retain(|(s, m)| {
            let hit = near(at, *m);
            if hit {
                out.insert(*s);
                open.push(*m);
            }
            !hit
        });
    }
    out
}

/// The 64 km squares within `reach_m` of latitude / longitude: the squares
/// of the zones that own the points around it and of their neighbours
/// (a region may be built in a zone's grid past the seam), so a ride near a zone seam or a band edge
/// reads both sides (spec 4.7.5 *E4c – built*). Sampled every 8 km.
pub fn squares_around(lat: f64, lon: f64, reach_m: f64) -> BTreeSet<Square> {
    let own = UtmZone::of(lat, lon);
    let (e0, n0) = own.forward(lat, lon);
    let step = f64::from(super::BLOCK_TILES) * super::TILE_M;
    let n = (reach_m / step).ceil() as i32;
    let mut out = BTreeSet::new();
    for i in -n..=n {
        for j in -n..=n {
            let (dx, dy) = (f64::from(i) * step, f64::from(j) * step);
            if dx.hypot(dy) > reach_m + 1.0 {
                continue;
            }
            let (plat, plon) = own.inverse(e0 + dx, n0 + dy);
            if !(-80.0..=84.0).contains(&plat) {
                continue;
            }
            // The zone there and both neighbours: a region may be built
            // in a zone's grid past the seam, beyond its overlap band
            // (squares the earth does not list cost nothing).
            let here = UtmZone::of(plat, plon);
            let mut zs = vec![here];
            for step in [-1i32, 1] {
                let n = (i32::from(here.number) - 1 + step).rem_euclid(60) as u8 + 1;
                if let Some(z) = UtmZone::new(n, here.south) {
                    zs.push(z);
                }
            }
            for z in zs {
                let t = crate::coverage::tile_at(z, plat, plon);
                out.insert(Square::of_tile(&t));
            }
        }
    }
    out
}

/// The coverage of the squares a ride read from the earth (spec 4.7.5
/// *Coverage (E5)*): each square manifest's bitmap ([`CoverageBitmap`];
/// a manifest without one – a region's square referenced unchanged – by
/// its tiles, as the merge computes it). Tiles of squares not read are
/// unknown.
#[derive(Debug, Clone, Default)]
pub struct EarthCoverage {
    squares: BTreeMap<Square, CoverageBitmap>,
}

impl EarthCoverage {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a checked square manifest's coverage.
    pub fn add(&mut self, m: &BlockManifest) -> Result<(), String> {
        let sq = Square::parse(&m.square).ok_or("not a square")?;
        let bits = match &m.coverage {
            Some(c) => CoverageBitmap::from_hex(c)?,
            None => CoverageBitmap::of_manifest(m)?,
        };
        self.squares.insert(sq, bits);
        Ok(())
    }

    /// The squares read.
    pub fn squares(&self) -> impl Iterator<Item = &Square> {
        self.squares.keys()
    }

    /// Whether the tile named `name` ("32N/448/5424") is built: what a
    /// ride requests as a level-0 tile (sea, far-only and unknown tiles
    /// are not requested).
    pub fn tile_built(&self, name: &str) -> bool {
        GridTile::parse(name).is_some_and(|t| self.state(t) == CoverageState::Built)
    }
}

impl Coverage for EarthCoverage {
    fn state(&self, tile: GridTile) -> CoverageState {
        let sq = Square::of_tile(&tile);
        match self.squares.get(&sq) {
            Some(b) => CoverageState::from_bits(b.get(tile.e_km - sq.e_km, tile.n_km - sq.n_km)),
            None => CoverageState::Unknown,
        }
    }
}

/// The frame and package head of a graph block (`.ocwblock` bytes,
/// checked by the caller): what the earth root does not list per zone –
/// the region's UTM frame its metres are in (its `PROJ` section) and its
/// tiles' size and samples. An earth ride takes its zone's frame from the
/// block at its start (spec 4.7.5 *E4c – built*).
pub fn block_frame(
    bytes: &[u8],
) -> Result<(crate::package::PackageHead, crate::geo::UtmFrame), String> {
    let f = super::files::read_block(bytes)?;
    let name = f.block.name();
    let head = crate::package::read_package_head(f.header)?;
    let at = 8 + 2 + name.len();
    let pkg = bytes.get(at..).ok_or("a block cut short")?;
    let spans = crate::package::section_list(pkg)?;
    let (_, r) = spans
        .iter()
        .find(|(t, _)| t == crate::geo::PROJECTION_TAG)
        .ok_or_else(|| format!("block {name}: no projection (PROJ)"))?;
    let proj = crate::geo::read_projection(
        pkg.get(r.clone())
            .ok_or_else(|| format!("block {name}: its projection is cut short"))?,
    )?;
    match proj {
        crate::geo::Projection::Utm(u) if u.zone == f.block.zone => Ok((head, u)),
        _ => Err(format!("block {name}: not in a UTM frame of its zone")),
    }
}

// --- the merge ----------------------------------------------------------------------

/// The 8 km blocks a region built (zone, south-west corner in km): what it
/// owns in a square it shares with another region.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Footprint(pub BTreeSet<(UtmZone, i32, i32)>);

impl Footprint {
    const B: i32 = super::BLOCK_TILES;

    fn cell(zone: UtmZone, e_km: i32, n_km: i32) -> (UtmZone, i32, i32) {
        (
            zone,
            e_km.div_euclid(Self::B) * Self::B,
            n_km.div_euclid(Self::B) * Self::B,
        )
    }

    fn block_cells(b: &GridBlock) -> Vec<(UtmZone, i32, i32)> {
        let k = (b.size / Self::B).max(1);
        let mut out = Vec::new();
        for i in 0..k {
            for j in 0..k {
                out.push(Self::cell(
                    b.zone,
                    b.e_km + i * Self::B,
                    b.n_km + j * Self::B,
                ));
            }
        }
        out
    }

    /// The blocks of `manifests`' graph blocks and level-0 tiles.
    pub fn of(manifests: &[BlockManifest]) -> Self {
        let mut f = BTreeSet::new();
        for m in manifests {
            for b in &m.blocks {
                if let Some(g) = GridBlock::parse(&b.name) {
                    f.extend(Self::block_cells(&g));
                }
            }
            for t in &m.tiles {
                if let Some(g) = GridTile::parse(&t.name) {
                    f.insert(Self::cell(g.zone, g.e_km, g.n_km));
                }
            }
        }
        Self(f)
    }

    fn has_block(&self, name: &str) -> bool {
        GridBlock::parse(name)
            .is_some_and(|b| Self::block_cells(&b).iter().any(|c| self.0.contains(c)))
    }

    fn has_tile(&self, name: &str) -> bool {
        GridTile::parse(name).is_some_and(|t| self.0.contains(&Self::cell(t.zone, t.e_km, t.n_km)))
    }
}

/// A region's freshly built squares, as [`merge`] takes them.
#[derive(Debug, Clone)]
pub struct RegionSquares {
    /// "black-forest-north".
    pub name: String,
    /// Its name for people, and the routes its blocks carry (from its
    /// root's zones).
    pub title: String,
    pub routes: Vec<super::routes::ZoneRoute>,
    /// Its per-region root's version, SHA-256 and source.
    pub version: String,
    pub root_sha256: Sha256Hash,
    pub source: String,
    /// Its square manifests with their exact bytes (checked against its
    /// root before).
    pub manifests: Vec<(BlockManifest, Vec<u8>)>,
    /// Its name files (from its root).
    pub names: Vec<NamesRef>,
    /// Its far view's licences.
    pub licences: Vec<LodLicence>,
    /// The border contracts its blocks set.
    pub border: Vec<BorderVertex>,
    /// What it was built from.
    pub built: Option<BuiltStamp>,
    /// Add the earth's fields to its square manifests (coverage, `built`,
    /// border vertices, names). Without (`--keep-manifests`), a square no
    /// other region shares is referenced byte for byte as the region's
    /// root has it (spec 4.7.5: today's squares referenced unchanged).
    pub enrich: bool,
}

/// What [`merge`] makes: the new root (to be signed) and the files to
/// write (only new ones: changed squares and super-squares).
#[derive(Debug, Clone)]
pub struct EarthMerge {
    pub root: EarthRoot,
    /// (path relative to the earth folder, bytes).
    pub files: Vec<(String, Vec<u8>)>,
    /// The region's squares whose manifest changed (written).
    pub squares_written: Vec<String>,
    /// The region's squares whose manifest stayed byte for byte.
    pub squares_kept: Vec<String>,
    /// The super-squares written, and how many kept their file.
    pub supers_written: Vec<String>,
    pub supers_kept: usize,
    /// Border vertices whose setter block lies in none of the region's
    /// squares (left out; the report names the count).
    pub border_unplaced: usize,
    /// False when the earth already holds exactly this (nothing to sign).
    pub changed: bool,
}

fn merged_square(
    old: Option<&BlockManifest>,
    new: &BlockManifest,
    feet: &Footprint,
    region: &RegionSquares,
    border: &[BorderVertex],
) -> Result<BlockManifest, String> {
    let mut m = match old {
        Some(o) => o.clone(),
        None => BlockManifest::empty(&Square::parse(&new.square).ok_or("not a square")?),
    };
    m.format = ROOT_FORMAT;
    let new_blocks: BTreeSet<&str> = new.blocks.iter().map(|b| b.name.as_str()).collect();
    m.blocks
        .retain(|b| !feet.has_block(&b.name) && !new_blocks.contains(b.name.as_str()));
    m.blocks.extend(new.blocks.iter().cloned());
    m.blocks.sort_by(|a, b| a.name.cmp(&b.name));
    let new_tiles: BTreeSet<&str> = new.tiles.iter().map(|t| t.name.as_str()).collect();
    m.tiles
        .retain(|t| !feet.has_tile(&t.name) && !new_tiles.contains(t.name.as_str()));
    m.tiles.extend(new.tiles.iter().cloned());
    m.tiles.sort_by(|a, b| a.name.cmp(&b.name));
    // The far view reaches far beyond the region: where the earth has a
    // far tile drawn from built land (`from` "level0…"), another region's
    // tile of the same place from the elevation model alone does not
    // replace it.
    let of_built = |l: &LodEntry| l.from.starts_with("level0");
    let old_built: BTreeSet<String> = m
        .lod
        .iter()
        .filter(|l| of_built(l))
        .map(|l| l.name.clone())
        .collect();
    let new_lod: BTreeMap<&str, &LodEntry> = new
        .lod
        .iter()
        .filter(|l| of_built(l) || !old_built.contains(&l.name))
        .map(|l| (l.name.as_str(), l))
        .collect();
    m.lod.retain(|l| !new_lod.contains_key(l.name.as_str()));
    m.lod.extend(new_lod.into_values().cloned());
    m.lod.sort_by(|a, b| a.name.cmp(&b.name));
    if region.enrich {
        let keys: BTreeSet<&str> = border.iter().map(|v| v.key.as_str()).collect();
        m.border
            .retain(|v| !feet.has_block(&v.block) && !keys.contains(v.key.as_str()));
        m.border.extend(border.iter().cloned());
        m.border.sort_by(|a, b| a.key.cmp(&b.key));
        let names: Vec<&NamesRef> = region
            .names
            .iter()
            .filter(|n| n.square == m.square)
            .collect();
        let levels: BTreeSet<u8> = names.iter().map(|n| n.level).collect();
        m.names.retain(|n| !levels.contains(&n.level));
        m.names.extend(names.into_iter().cloned());
        m.names.sort_by_key(|n| n.level);
        // The stamp of the region that built land here: a region whose far
        // view only reaches into the square does not take it over.
        let builds = !new.blocks.is_empty() || !new.tiles.is_empty();
        if let Some(b) = &region.built
            && (builds || m.built.is_none() || (m.blocks.is_empty() && m.tiles.is_empty()))
        {
            m.built = Some(b.clone());
        }
    }
    if region.enrich || m.coverage.is_some() {
        m.coverage = Some(CoverageBitmap::of_manifest(&m)?.to_hex());
    }
    m.set_min_app();
    Ok(m)
}

/// Merges `region` into the earth `prev` (its root and its root file's
/// SHA-256; `None`: the first merge) at `created_unix_s`. `read` gives a
/// file of the earth folder by its path; every super-square and manifest
/// read is checked by its size and SHA-256 in the level above. Only the
/// region's squares, their super-squares and the root change.
pub fn merge(
    prev: Option<(&EarthRoot, Sha256Hash)>,
    read: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
    region: &RegionSquares,
    created_unix_s: i64,
) -> Result<EarthMerge, String> {
    if region.name.is_empty()
        || !region
            .name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err(format!(
            "{:?}: not a region name (letters, digits, - _ .)",
            region.name
        ));
    }
    let empty = EarthRoot {
        format: EARTH_FORMAT,
        min_app: None,
        version: String::new(),
        created_unix_s: 0,
        previous: None,
        supers: Vec::new(),
        licences: Vec::new(),
        regions: Vec::new(),
    };
    let old_root = prev.map_or(&empty, |(r, _)| r);
    let manifests: Vec<BlockManifest> = region.manifests.iter().map(|(m, _)| m.clone()).collect();
    let feet = Footprint::of(&manifests);
    // The region's squares and the border vertices of each (by the setter
    // block's square).
    let mut squares: BTreeMap<Square, (&BlockManifest, &[u8])> = BTreeMap::new();
    for (m, b) in &region.manifests {
        let sq = Square::parse(&m.square).ok_or_else(|| format!("{}: not a square", m.square))?;
        if squares.insert(sq, (m, b)).is_some() {
            return Err(format!("square {} twice in the region", m.square));
        }
    }
    let mut border: BTreeMap<Square, Vec<BorderVertex>> = BTreeMap::new();
    let mut border_unplaced = 0;
    if region.enrich {
        for v in &region.border {
            match GridBlock::parse(&v.block).map(|b| Square::of_block(&b)) {
                Some(sq) if squares.contains_key(&sq) => {
                    border.entry(sq).or_default().push(v.clone())
                }
                _ => border_unplaced += 1,
            }
        }
    }
    // The super-squares the region touches, loaded once.
    let mut supers: BTreeMap<SuperKey, SuperSquare> = BTreeMap::new();
    for sq in squares.keys() {
        let key = SuperKey::of_square(sq);
        if supers.contains_key(&key) {
            continue;
        }
        let s = match old_root.supers.iter().find(|s| s.key == key.name()) {
            Some(r) => check_super(r, &read(&r.path)?)?,
            None => SuperSquare {
                format: EARTH_FORMAT,
                min_app: None,
                key: key.name(),
                squares: Vec::new(),
            },
        };
        supers.insert(key, s);
    }
    let mut files = Vec::new();
    let mut written = Vec::new();
    let mut kept = Vec::new();
    for (sq, (new, new_bytes)) in &squares {
        let key = SuperKey::of_square(sq);
        let sup = supers.get_mut(&key).expect("loaded above");
        let old_ref = sup.squares.iter().find(|r| r.square == new.square).cloned();
        let old = match &old_ref {
            Some(r) => Some(check_manifest(r, &read(&r.path)?)?),
            None => None,
        };
        let bytes = if !region.enrich && old.is_none() {
            // Byte for byte as the region's root lists it.
            new_bytes.to_vec()
        } else {
            let no_border = Vec::new();
            let b = border.get(sq).unwrap_or(&no_border);
            merged_square(old.as_ref(), new, &feet, region, b)?.to_bytes()
        };
        if old_ref.as_ref().is_some_and(|r| r.sha256 == sha256(&bytes)) {
            kept.push(new.square.clone());
            continue;
        }
        let m: BlockManifest =
            serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", new.square))?;
        let path = format!("{MANIFESTS_DIR}/{}.json", sha256(&bytes));
        let r = m.reference(path.clone(), &bytes);
        sup.squares.retain(|x| x.square != new.square);
        sup.squares.push(r);
        files.push((path, bytes));
        written.push(new.square.clone());
    }
    // The super-squares: written where a square changed.
    let mut root = old_root.clone();
    let mut supers_written = Vec::new();
    for (key, mut s) in supers {
        s.squares.sort_by(|a, b| a.square.cmp(&b.square));
        s.format = EARTH_FORMAT;
        let bytes = s.to_bytes();
        let sha = sha256(&bytes);
        let name = key.name();
        if root.supers.iter().any(|r| r.key == name && r.sha256 == sha) {
            continue;
        }
        let path = format!("{SUPERS_DIR}/{sha}.json");
        root.supers.retain(|r| r.key != name);
        root.supers.push(SuperRef {
            key: name.clone(),
            path: path.clone(),
            size: bytes.len() as u64,
            sha256: sha,
            squares: s.squares.len() as u32,
            bytes: s.squares.iter().map(|m| m.bytes).sum(),
        });
        files.push((path, bytes));
        supers_written.push(name);
    }
    root.supers.sort_by(|a, b| a.key.cmp(&b.key));
    let supers_kept = root.supers.len() - supers_written.len();
    // The regions and licences.
    for l in &region.licences {
        if !root.licences.iter().any(|x| x.name == l.name) {
            root.licences.push(l.clone());
        }
    }
    root.licences.sort_by(|a, b| a.name.cmp(&b.name));
    let mut sq_names: Vec<String> = squares.keys().map(Square::name).collect();
    sq_names.sort();
    let mut entry = EarthRegion {
        name: region.name.clone(),
        title: region.title.clone(),
        version: region.version.clone(),
        root_sha256: region.root_sha256,
        source: region.source.clone(),
        squares: sq_names,
        built: squares
            .iter()
            .filter(|(_, (m, _))| !m.blocks.is_empty() || !m.tiles.is_empty())
            .map(|(sq, _)| sq.name())
            .collect(),
        routes: region.routes.clone(),
        merged_in: String::new(),
    };
    entry.built.sort();
    let same_region = root.regions.iter().any(|g| {
        entry.merged_in.clone_from(&g.merged_in);
        *g == entry
    });
    let changed = !files.is_empty() || !same_region || prev.is_none();
    let version = EarthVersion::next(
        prev.and_then(|(r, _)| EarthVersion::parse(&r.version)),
        created_unix_s,
    );
    if !same_region {
        root.regions.retain(|g| g.name != region.name);
        entry.merged_in = version.to_string();
        root.regions.push(entry);
        root.regions.sort_by(|a, b| a.name.cmp(&b.name));
    }
    root.format = EARTH_FORMAT;
    root.version = version.to_string();
    root.created_unix_s = created_unix_s;
    root.previous = prev.map(|(r, sha)| EarthPrevious {
        version: r.version.clone(),
        sha256: sha,
    });
    root.min_app = format::min_app_for([&format::EARTH_ROOT]);
    Ok(EarthMerge {
        root,
        files,
        squares_written: written,
        squares_kept: kept,
        supers_written,
        supers_kept,
        border_unplaced,
        changed,
    })
}
