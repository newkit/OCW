//! The signed manifests of a world version (spec 4.7.4 S-3c, *Signatures
//! per tile and versions*): one **root manifest** per version
//! (`root.json`, signed under [`ROOT_CONTEXT`] like a package's manifest:
//! the signing key's certificate, the signed JSON as raw bytes and the
//! signature) that lists the **block manifests** by SHA-256 – one per
//! 64 × 64 km square of a zone – and each block manifest lists the files of
//! its square with their size and SHA-256: the graph blocks (`.ocwblock`),
//! the level-0 tiles (`.ocwtile`, with their parts) and the far view's
//! L1 / L2 tiles (`.ocwlod`). A Merkle tree of two levels: one signature
//! covers a version of the whole world, the checks are per file, and
//! nothing is used before its check.
//!
//! - A block manifest holds no version: an unchanged square has the same
//!   bytes and hash in the next version, so it is stored and fetched once
//!   (content-addressed: `manifests/<sha256>.json`).
//! - Which files list which content is the block manifest's business
//!   alone: a tile entry lists the tile file's parts (`record`, `sections`,
//!   `ortho` and, since Q11 (a), `stream` – the record with the tile's own
//!   details, the range the stream fetches, with its SHA-256) and a block
//!   entry the block file; the tiles' details living only in the tile
//!   files (Q11 (a)) changed the files and their parts, not this format.
//! - The root replaces S-3a's `grid.json` and S-3b's `lod.json` for a
//!   signed version: [`OpenedRoot::index`] gives both back from the checked
//!   manifests, so everything that reads a grid or a pyramid reads a
//!   signed version the same way. The unsigned indexes stay for local test
//!   builds (with the unsigned switch).
//!
//! Pure and wasm-safe: the files come from the caller.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use super::files::{BlockEntry, GridIndex, INDEX_FORMAT, TileEntry, ZoneEntry};
use super::{GridBlock, GridTile};
use crate::geo::UtmZone;
use crate::lod::LodName;
use crate::lod::index::{LOD_INDEX_FORMAT, LodEntry, LodIndex, LodLicence};
use crate::manifest::{
    Sha256Hash, SignedDocument, SigningKeyPair, TrustStatus, TrustStore, UnsignedPolicy,
    VerifyError, apply_policy, sha256,
};

/// The context string of the root manifest's signature.
pub const ROOT_CONTEXT: &[u8] = b"OCW world root v1\0";
/// The root manifest's file name in a version's folder.
pub const ROOT_FILE: &str = "root.json";
/// The pointer to the newest version beside the versions' folders (its
/// text: the version's folder name).
pub const LATEST_FILE: &str = "latest";
/// The folder of the block manifests in a version's folder.
pub const MANIFESTS_DIR: &str = "manifests";
/// The format this reader writes and reads.
pub const ROOT_FORMAT: u32 = 1;
/// A block manifest's square (km).
pub const SQUARE_KM: i32 = 64;
/// Largest root manifest accepted (Europe's land: about 2,500 squares).
pub const MAX_ROOT_BYTES: usize = 16 << 20;
/// Largest block manifest accepted (4,096 tiles of about 300 bytes each).
pub const MAX_MANIFEST_BYTES: usize = 8 << 20;

/// A block manifest's 64 × 64 km square of a zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Square {
    pub zone: UtmZone,
    /// South-west corner (km, multiples of [`SQUARE_KM`]).
    pub e_km: i32,
    pub n_km: i32,
}

impl Square {
    /// The square holding the kilometre `(e_km, n_km)` of `zone`.
    pub fn containing(zone: UtmZone, e_km: i32, n_km: i32) -> Self {
        Self {
            zone,
            e_km: e_km.div_euclid(SQUARE_KM) * SQUARE_KM,
            n_km: n_km.div_euclid(SQUARE_KM) * SQUARE_KM,
        }
    }

    pub fn of_tile(t: &GridTile) -> Self {
        Self::containing(t.zone, t.e_km, t.n_km)
    }

    pub fn of_block(b: &GridBlock) -> Self {
        Self::containing(b.zone, b.e_km, b.n_km)
    }

    pub fn of_lod(l: &LodName) -> Self {
        Self::containing(l.zone, l.e_km, l.n_km)
    }

    /// "32N/448/5376/64".
    pub fn name(&self) -> String {
        format!(
            "{}/{}/{}/{SQUARE_KM}",
            self.zone.label(),
            self.e_km,
            self.n_km
        )
    }

    pub fn parse(s: &str) -> Option<Self> {
        let mut it = s.split('/');
        let zone = UtmZone::parse(it.next()?)?;
        let e_km: i32 = it.next()?.parse().ok()?;
        let n_km: i32 = it.next()?.parse().ok()?;
        let size: i32 = it.next()?.parse().ok()?;
        let sq = Self::containing(zone, e_km, n_km);
        (it.next().is_none() && size == SQUARE_KM && sq.e_km == e_km && sq.n_km == n_km)
            .then_some(sq)
    }
}

/// A zone of the version: what its tiles' package header holds, its
/// graph blocks in the order they join and its route list.
///
/// Unknown fields are ignored since v9.97 (the signature covers them; an
/// app of v9.96 or before refuses a root with a route list).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RootZone {
    /// "32N".
    pub zone: String,
    pub easting0: f64,
    pub northing0: f64,
    pub name: String,
    pub origin: (f64, f64),
    pub tile_size_m: f32,
    pub samples: u32,
    /// The zone's graph blocks by name, in the order the index had them
    /// (they are joined in this order).
    pub blocks: Vec<String>,
    /// The routes the zone's graph blocks carry (spec 4.7.4 *The route
    /// list in the root*): what the apps list before any block is
    /// fetched. Missing in roots signed before v9.97.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub routes: Vec<super::routes::ZoneRoute>,
}

/// A block manifest in the root. Unknown fields are ignored (spec 4.7.5
/// E4a): the entry is checked by what it names – the manifest's size and
/// SHA-256 – and the root's signature covers any field it does not know.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestRef {
    /// "32N/448/5376/64".
    pub square: String,
    /// Relative to the root's folder (`manifests/<sha256>.json`).
    pub path: String,
    pub size: u64,
    pub sha256: Sha256Hash,
    /// What it lists (for logs and download sizes before fetching it).
    #[serde(default)]
    pub tiles: u32,
    #[serde(default)]
    pub blocks: u32,
    #[serde(default)]
    pub lod: u32,
    /// Bytes of the files it lists.
    #[serde(default)]
    pub bytes: u64,
}

/// The far view's pyramid of the version: where it came from and the
/// licences of its sources (the tiles are in the block manifests).
/// Unknown fields are ignored (E4a; signed with the root). A licence term
/// an older app must show would come with the root's `min_app`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RootLod {
    pub source: String,
    pub licences: Vec<LodLicence>,
}

/// The root manifest (the signed JSON of `root.json`). Unknown fields are
/// ignored since v9.97 (fields are only added; the signature covers them,
/// checked over the raw signed bytes, never a re-serialised copy).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RootManifest {
    pub format: u32,
    /// The oldest app that reads this root (spec 4.7.5 E4a; absent: any):
    /// written by [`BuiltRoot::set_min_app`] only when a revision of
    /// [`super::format::REVISIONS`] needs it, checked before the rest of
    /// the root is parsed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_app: Option<String>,
    /// The world version ("2026.12.06", plus a build number when rebuilt
    /// the same day; a test build's label).
    pub version: String,
    /// When it was signed (the signing key's validity is checked at it).
    pub created_unix_s: i64,
    /// What it was built from (for logs).
    pub source: String,
    pub zones: Vec<RootZone>,
    pub manifests: Vec<ManifestRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lod: Option<RootLod>,
    /// The name index (spec 4.7.5 E4, 3.2.1 Q1): per square and level its
    /// file of place and road names ([`super::names`]), for the globe's
    /// labels and for naming a picked start point without any graph
    /// block. Listed beside the square manifests, which stay as they are
    /// (an app before it ignores the field). Empty in roots signed before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub names: Vec<NamesRef>,
}

/// A name file of the root ([`RootManifest::names`]). Unknown fields are
/// ignored (checked by size and SHA-256; signed with the root).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NamesRef {
    /// "32N/448/5376/64".
    pub square: String,
    /// 0: places and major roads, 1: streets ([`super::names::NameLevel`]).
    pub level: u8,
    /// Relative to the root's folder (`names/32N/448_5376_64.0.ocwnames`).
    pub path: String,
    pub size: u64,
    pub sha256: Sha256Hash,
    /// What it holds (for logs).
    #[serde(default)]
    pub places: u32,
    #[serde(default)]
    pub roads: u32,
}

impl BuiltRoot {
    /// Adds the name files `names` (spec 4.7.5 E4) to the root and its
    /// files: each square's files by level, referenced by SHA-256.
    pub fn add_names(&mut self, names: &[super::names::NameIndex]) {
        for f in names {
            let bytes = super::names::write(f);
            let path = f.path();
            self.root.names.push(NamesRef {
                square: f.square.name(),
                level: f.level.code(),
                path: path.clone(),
                size: bytes.len() as u64,
                sha256: sha256(&bytes),
                places: f.places.len() as u32,
                roads: f.roads.len() as u32,
            });
            self.files.push((path, bytes));
        }
        self.root
            .names
            .sort_by(|a, b| a.square.cmp(&b.square).then(a.level.cmp(&b.level)));
        self.set_min_app();
    }

    /// Writes the root's `min_app` from the revisions it uses (spec 4.7.5
    /// E4a; none when every app that checks it reads them: see
    /// [`super::format`]). [`build`] and [`Self::add_names`] call it; a
    /// caller that adds a revision's content by hand calls it again.
    pub fn set_min_app(&mut self) {
        self.root.min_app = super::format::min_app_for(root_revisions(&self.root));
    }
}

/// The revisions of [`super::format::REVISIONS`] a root uses.
pub fn root_revisions(r: &RootManifest) -> Vec<&'static super::format::Revision> {
    use super::format::{ROOT_NAMES, ROOT_ROUTES};
    let mut out = Vec::new();
    if r.zones.iter().any(|z| !z.routes.is_empty()) {
        out.push(&ROOT_ROUTES);
    }
    if !r.names.is_empty() {
        out.push(&ROOT_NAMES);
    }
    out
}

/// The revisions a square manifest uses: its blocks' format (the 8 km
/// blocks are `OCWBLK03`) and the earth root's fields (spec 4.7.5 *E4b –
/// built*: border vertices, coverage bitmap, `built` stamp, names – fields
/// 0.2.14 refuses, so [`super::format::LENIENT_INDEXES`]).
pub fn manifest_revisions(m: &BlockManifest) -> Vec<&'static super::format::Revision> {
    let mut out = Vec::new();
    let keyed = m
        .blocks
        .iter()
        .any(|b| GridBlock::parse(&b.name).is_some_and(|n| n.size == super::BLOCK_TILES));
    if keyed {
        out.push(&super::format::KEYED_BLOCKS);
    }
    if m.has_earth_fields() {
        out.push(&super::format::LENIENT_INDEXES);
    }
    out
}

/// A block manifest: the files of one square (no version: see the module
/// docs). Unknown fields are ignored since E4a (spec 4.7.5): the manifest
/// is checked by its size and SHA-256 in the signed root before it is
/// parsed, so a field this app does not know is covered all the same;
/// apps up to 0.2.14 still refuse one ([`super::format::LENIENT_INDEXES`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BlockManifest {
    pub format: u32,
    /// The oldest app that reads this square's files (spec 4.7.5 E4a;
    /// absent: any) – e.g. a newer graph block format it lists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_app: Option<String>,
    pub square: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocks: Vec<BlockEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tiles: Vec<TileEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lod: Vec<LodEntry>,
    /// The earth root's fields (spec 4.7.5 *E4b – built*), only in the
    /// square manifests of `earth/` (a per-region root's stay without, so
    /// apps up to 0.2.14 keep reading those): the border contracts set by
    /// the square's blocks, sorted by key.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub border: Vec<super::earth::BorderVertex>,
    /// The coverage bitmap: 2 bits per 1 km tile (4,096 tiles, 1 kB, as
    /// hex; [`super::earth::CoverageBitmap`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coverage: Option<String>,
    /// What the square was built from, and when.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub built: Option<super::earth::BuiltStamp>,
    /// The square's name files (spec 4.7.5 *E4's name index*: in the earth
    /// they move from the root into the square manifests).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub names: Vec<NamesRef>,
}

impl BlockManifest {
    /// An empty manifest of `square`.
    pub fn empty(square: &Square) -> Self {
        Self {
            format: ROOT_FORMAT,
            min_app: None,
            square: square.name(),
            blocks: Vec::new(),
            tiles: Vec::new(),
            lod: Vec::new(),
            border: Vec::new(),
            coverage: None,
            built: None,
            names: Vec::new(),
        }
    }

    /// Whether it carries any of the earth root's fields (then it needs
    /// [`super::format::LENIENT_INDEXES`]).
    pub fn has_earth_fields(&self) -> bool {
        !self.border.is_empty()
            || self.coverage.is_some()
            || self.built.is_some()
            || !self.names.is_empty()
    }

    /// Writes its `min_app` from the revisions it uses (E4a's rule).
    pub fn set_min_app(&mut self) {
        self.min_app = super::format::min_app_for(manifest_revisions(self));
    }

    /// Every file it lists: (path, size, SHA-256).
    pub fn files(&self) -> impl Iterator<Item = (&str, u64, Sha256Hash)> {
        self.blocks
            .iter()
            .map(|b| (b.path.as_str(), b.size, b.sha256))
            .chain(
                self.tiles
                    .iter()
                    .map(|t| (t.path.as_str(), t.size, t.sha256)),
            )
            .chain(self.lod.iter().map(|l| (l.path.as_str(), l.size, l.sha256)))
            .chain(
                self.names
                    .iter()
                    .map(|n| (n.path.as_str(), n.size, n.sha256)),
            )
    }

    /// Its reference from a root or super-square at `path`.
    pub fn reference(&self, path: String, bytes: &[u8]) -> ManifestRef {
        ManifestRef {
            square: self.square.clone(),
            path,
            size: bytes.len() as u64,
            sha256: sha256(bytes),
            tiles: self.tiles.len() as u32,
            blocks: self.blocks.len() as u32,
            lod: self.lod.len() as u32,
            bytes: self.bytes_listed(),
        }
    }

    /// Its bytes as stored (compact JSON: the same content gives the same
    /// bytes and hash in every version).
    pub fn to_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("serialisable")
    }

    /// Bytes of the files it lists (blocks, tiles, far view).
    pub fn bytes_listed(&self) -> u64 {
        self.blocks.iter().map(|b| b.size).sum::<u64>()
            + self.tiles.iter().map(|t| t.size).sum::<u64>()
            + self.lod.iter().map(|l| l.size).sum::<u64>()
    }
}

/// What [`build`] makes: the root (to be signed) and the block manifests'
/// files (path, bytes).
#[derive(Debug, Clone)]
pub struct BuiltRoot {
    pub root: RootManifest,
    pub files: Vec<(String, Vec<u8>)>,
}

/// The root and block manifests of a version from its grid index and / or
/// its pyramid's index (both in the root's folder, their paths relative to
/// it): every file they list goes into the block manifest of its square.
pub fn build(
    grid: Option<&GridIndex>,
    lod: Option<&LodIndex>,
    version: &str,
    created_unix_s: i64,
) -> Result<BuiltRoot, String> {
    check_version(version)?;
    let mut squares: BTreeMap<Square, BlockManifest> = BTreeMap::new();
    fn of(squares: &mut BTreeMap<Square, BlockManifest>, sq: Square) -> &mut BlockManifest {
        squares
            .entry(sq)
            .or_insert_with(|| BlockManifest::empty(&sq))
    }
    let mut zones = Vec::new();
    let mut sources = Vec::new();
    if let Some(g) = grid {
        sources.push(g.source.clone());
        for z in &g.zones {
            let zone = z.frame()?.zone;
            for b in &z.blocks {
                let name = GridBlock::parse(&b.name)
                    .ok_or_else(|| format!("{}: not a graph block", b.name))?;
                if name.zone != zone {
                    return Err(format!("{}: not of zone {}", b.name, z.zone));
                }
                of(&mut squares, Square::of_block(&name))
                    .blocks
                    .push(b.clone());
            }
            for t in &z.tiles {
                let name =
                    GridTile::parse(&t.name).ok_or_else(|| format!("{}: not a tile", t.name))?;
                if name.zone != zone {
                    return Err(format!("{}: not of zone {}", t.name, z.zone));
                }
                of(&mut squares, Square::of_tile(&name))
                    .tiles
                    .push(t.clone());
            }
            zones.push(RootZone {
                zone: z.zone.clone(),
                easting0: z.easting0,
                northing0: z.northing0,
                name: z.name.clone(),
                origin: z.origin,
                tile_size_m: z.tile_size_m,
                samples: z.samples,
                blocks: z.blocks.iter().map(|b| b.name.clone()).collect(),
                routes: z.routes.clone(),
            });
        }
    }
    let root_lod = match lod {
        Some(ix) => {
            sources.push(ix.source.clone());
            for t in &ix.tiles {
                let n = LodName::parse(&t.name)
                    .ok_or_else(|| format!("{}: not a pyramid tile", t.name))?;
                of(&mut squares, Square::of_lod(&n)).lod.push(t.clone());
            }
            Some(RootLod {
                source: ix.source.clone(),
                licences: ix.licences.clone(),
            })
        }
        None => None,
    };
    let mut files = Vec::new();
    let mut manifests = Vec::new();
    for (sq, mut m) in squares {
        m.lod.sort_by(|a, b| a.name.cmp(&b.name));
        m.min_app = super::format::min_app_for(manifest_revisions(&m));
        let bytes = m.to_bytes();
        let sha = sha256(&bytes);
        let path = format!("{MANIFESTS_DIR}/{sha}.json");
        manifests.push(ManifestRef {
            square: sq.name(),
            path: path.clone(),
            size: bytes.len() as u64,
            sha256: sha,
            tiles: m.tiles.len() as u32,
            blocks: m.blocks.len() as u32,
            lod: m.lod.len() as u32,
            bytes: m.bytes_listed(),
        });
        files.push((path, bytes));
    }
    sources.dedup();
    let mut built = BuiltRoot {
        root: RootManifest {
            format: ROOT_FORMAT,
            min_app: None,
            version: version.into(),
            created_unix_s,
            source: sources.join(" + "),
            zones,
            manifests,
            lod: root_lod,
            names: Vec::new(),
        },
        files,
    };
    built.set_min_app();
    Ok(built)
}

/// A version's name is a folder name: letters, digits, `.`, `-`, `_`.
pub fn check_version(v: &str) -> Result<(), String> {
    let ok = !v.is_empty()
        && v.len() <= 64
        && v != "."
        && v != ".."
        && v.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    if ok {
        Ok(())
    } else {
        Err(format!(
            "{v:?}: not a world version (letters, digits, . - _)"
        ))
    }
}

/// The version a `latest` file names.
pub fn read_latest(text: &str) -> Result<String, String> {
    let v = text.trim();
    check_version(v).map_err(|e| format!("latest: {e}"))?;
    Ok(v.to_string())
}

/// `root.json` signed by `key`.
pub fn to_signed_json(root: &RootManifest, key: &SigningKeyPair) -> String {
    let doc = key.sign_document(ROOT_CONTEXT, root);
    serde_json::to_string_pretty(&doc).expect("serialisable") + "\n"
}

/// `root.json` without a signature (local test builds: loads only with the
/// unsigned switch).
pub fn to_unsigned_json(root: &RootManifest) -> String {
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

/// A root manifest read and checked: its content, its SHA-256 (the
/// version's identity – a ride and its server name it) and who vouched for
/// it.
#[derive(Debug, Clone)]
pub struct OpenedRoot {
    pub root: RootManifest,
    pub sha256: Sha256Hash,
    pub trust: TrustStatus,
}

/// Why a root was not opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RootError {
    /// Not a root manifest, or one this app cannot read.
    Malformed(String),
    /// A root for a newer app (its `min_app`, or a newer format): "please
    /// update" (spec 4.7.5 E4a).
    NeedsUpdate(super::format::NeedsUpdate),
    /// The signature check (or the policy) refused it.
    Verify(VerifyError),
}

impl std::fmt::Display for RootError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Malformed(e) => write!(f, "root manifest: {e}"),
            Self::NeedsUpdate(e) => write!(f, "{e}"),
            Self::Verify(e) => write!(f, "root manifest: {e}"),
        }
    }
}

impl From<RootError> for String {
    fn from(e: RootError) -> String {
        e.to_string()
    }
}

/// Reads `root.json` and checks its signature against `trust` at
/// `now_unix_s` (a root by an unknown or revoked key, a changed byte, an
/// unsigned root: refused, or – trust failures only – let through with a
/// warning under [`UnsignedPolicy::Warn`], the local builds' switch).
pub fn open_root(
    bytes: &[u8],
    trust: &TrustStore,
    now_unix_s: i64,
    policy: UnsignedPolicy,
) -> Result<OpenedRoot, RootError> {
    let bad = |e: String| RootError::Malformed(e);
    if bytes.len() > MAX_ROOT_BYTES {
        return Err(bad(format!("larger than {} MB", MAX_ROOT_BYTES >> 20)));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| bad("not UTF-8".into()))?;
    let probe: Probe = serde_json::from_str(text).map_err(|e| bad(e.to_string()))?;
    // A root for a newer app says so before anything else of it is read
    // (spec 4.7.5 E4a): its `min_app`, then a newer format number.
    super::format::check_json_min_app(probe.signed.get(), ROOT_FILE)
        .map_err(RootError::NeedsUpdate)?;
    let newer_format = |fmt: Option<u64>| match fmt {
        Some(f) if f != u64::from(ROOT_FORMAT) => Some(RootError::NeedsUpdate(
            super::format::NeedsUpdate::newer(format!("{ROOT_FILE}: format {f}")),
        )),
        _ => None,
    };
    let root: RootManifest = serde_json::from_str(probe.signed.get()).map_err(|e| {
        // A newer format is "please update", not "damaged".
        let fmt = serde_json::from_str::<serde_json::Value>(probe.signed.get())
            .ok()
            .and_then(|v| v.get("format")?.as_u64());
        newer_format(fmt).unwrap_or_else(|| bad(e.to_string()))
    })?;
    if let Some(e) = newer_format(Some(u64::from(root.format))) {
        return Err(e);
    }
    check_root(&root).map_err(bad)?;
    let checked = match probe.signature {
        None => Err(VerifyError::Unsigned),
        Some(_) => {
            let doc: SignedDocument =
                serde_json::from_str(text).map_err(|e| bad(format!("signature: {e}")))?;
            doc.verify_signer(trust, ROOT_CONTEXT, root.created_unix_s, now_unix_s)
        }
    };
    let trust = apply_policy(checked, policy).map_err(RootError::Verify)?;
    Ok(OpenedRoot {
        root,
        sha256: sha256(bytes),
        trust,
    })
}

pub(crate) fn check_path(p: &str) -> Result<(), String> {
    if p.is_empty()
        || p.starts_with('/')
        || p.contains(['\\', '?', '#', ':'])
        || p.split('/').any(|s| s.is_empty() || s == "." || s == "..")
    {
        return Err(format!("{p:?}: not a relative path"));
    }
    Ok(())
}

fn check_root(r: &RootManifest) -> Result<(), String> {
    if r.format != ROOT_FORMAT {
        return Err(format!(
            "format {} is not supported; please update the app",
            r.format
        ));
    }
    check_version(&r.version)?;
    let mut seen = BTreeSet::new();
    for z in &r.zones {
        UtmZone::parse(&z.zone).ok_or_else(|| format!("{}: not a UTM zone", z.zone))?;
        if !seen.insert(z.zone.clone()) {
            return Err(format!("zone {} twice", z.zone));
        }
    }
    let mut squares = BTreeSet::new();
    for m in &r.manifests {
        check_path(&m.path)?;
        Square::parse(&m.square).ok_or_else(|| format!("{}: not a square", m.square))?;
        if !squares.insert(m.square.clone()) {
            return Err(format!("square {} twice", m.square));
        }
    }
    let mut names = BTreeSet::new();
    for n in &r.names {
        check_path(&n.path)?;
        Square::parse(&n.square).ok_or_else(|| format!("{}: not a square", n.square))?;
        if !names.insert((n.square.clone(), n.level)) {
            return Err(format!(
                "names of square {} level {} twice",
                n.square, n.level
            ));
        }
    }
    Ok(())
}

/// A version's grid and pyramid as the unsigned indexes gave them, from
/// the checked manifests.
#[derive(Debug, Clone, PartialEq)]
pub struct RootIndex {
    pub grid: Option<GridIndex>,
    pub lod: Option<LodIndex>,
}

impl OpenedRoot {
    /// The block manifest `r` of this root from its bytes: refused unless
    /// its size and SHA-256 are the root's and every file it lists lies in
    /// its square.
    pub fn manifest(&self, r: &ManifestRef, bytes: &[u8]) -> Result<BlockManifest, String> {
        check_manifest(r, bytes)
    }

    /// The grid index and the pyramid's index of the version from every one
    /// of its block manifests (checked by [`Self::manifest`]).
    pub fn index(&self, manifests: &[BlockManifest]) -> Result<RootIndex, String> {
        let r = &self.root;
        let have: BTreeSet<&str> = manifests.iter().map(|m| m.square.as_str()).collect();
        if let Some(m) = r
            .manifests
            .iter()
            .find(|m| !have.contains(m.square.as_str()))
        {
            return Err(format!("the manifest of square {} is missing", m.square));
        }
        let mut blocks: BTreeMap<&str, &BlockEntry> = BTreeMap::new();
        let mut tiles: BTreeMap<String, Vec<&TileEntry>> = BTreeMap::new();
        let mut lod: Vec<LodEntry> = Vec::new();
        for m in manifests {
            for b in &m.blocks {
                blocks.insert(b.name.as_str(), b);
            }
            for t in &m.tiles {
                let zone = t.name.split('/').next().unwrap_or_default().to_string();
                tiles.entry(zone).or_default().push(t);
            }
            lod.extend(m.lod.iter().cloned());
        }
        let mut zones = Vec::with_capacity(r.zones.len());
        let mut used = 0usize;
        for z in &r.zones {
            let mut entry = ZoneEntry {
                zone: z.zone.clone(),
                easting0: z.easting0,
                northing0: z.northing0,
                name: z.name.clone(),
                origin: z.origin,
                tile_size_m: z.tile_size_m,
                samples: z.samples,
                blocks: Vec::with_capacity(z.blocks.len()),
                tiles: Vec::new(),
                routes: z.routes.clone(),
            };
            for name in &z.blocks {
                let b = blocks
                    .get(name.as_str())
                    .ok_or_else(|| format!("graph block {name} is in no block manifest"))?;
                entry.blocks.push((*b).clone());
                used += 1;
            }
            let frame = entry.frame()?;
            let mut ts: Vec<(crate::package::TileKey, TileEntry)> = Vec::new();
            for t in tiles.remove(&z.zone).unwrap_or_default() {
                let k = GridTile::parse(&t.name)
                    .and_then(|g| g.key_in(&frame))
                    .ok_or_else(|| format!("{}: not in zone {}'s frame", t.name, z.zone))?;
                ts.push((k, t.clone()));
            }
            ts.sort_by_key(|(k, _)| *k);
            entry.tiles = ts.into_iter().map(|(_, t)| t).collect();
            zones.push(entry);
        }
        if used != blocks.len() {
            return Err("a block manifest lists a graph block no zone of the root has".into());
        }
        if let Some((zone, _)) = tiles.into_iter().next() {
            return Err(format!(
                "a block manifest lists tiles of zone {zone}, which the root does not have"
            ));
        }
        let grid = (!zones.is_empty()).then(|| GridIndex {
            format: INDEX_FORMAT,
            version: r.version.clone(),
            source: r.source.clone(),
            zones,
        });
        let lod = match &r.lod {
            Some(l) => {
                lod.sort_by(|a, b| a.name.cmp(&b.name));
                Some(LodIndex {
                    format: LOD_INDEX_FORMAT,
                    version: r.version.clone(),
                    source: l.source.clone(),
                    licences: l.licences.clone(),
                    tiles: lod,
                })
            }
            None if lod.is_empty() => None,
            None => return Err("pyramid tiles without the root's pyramid entry".into()),
        };
        Ok(RootIndex { grid, lod })
    }
}

/// A square manifest `r` from its bytes: refused unless its size and
/// SHA-256 are the ones `r` names (checked over the exact bytes, before
/// anything is parsed), its `min_app` is this app's or older and every
/// file it lists lies in its square. The per-region roots and the earth
/// root's super-squares both check their manifests with it.
pub fn check_manifest(r: &ManifestRef, bytes: &[u8]) -> Result<BlockManifest, String> {
    if bytes.len() > MAX_MANIFEST_BYTES || bytes.len() as u64 != r.size || sha256(bytes) != r.sha256
    {
        return Err(format!(
            "{}: does not match its SHA-256 in the root manifest",
            r.path
        ));
    }
    // Checked over its exact bytes above; now its `min_app` (spec
    // 4.7.5 E4a) before the rest of it is parsed.
    let text = std::str::from_utf8(bytes).map_err(|_| format!("{}: not UTF-8", r.path))?;
    super::format::check_json_min_app(text, &r.path).map_err(String::from)?;
    let m: BlockManifest = serde_json::from_str(text).map_err(|e| format!("{}: {e}", r.path))?;
    if m.format != ROOT_FORMAT {
        return Err(
            super::format::NeedsUpdate::newer(format!("{}: format {}", r.path, m.format)).into(),
        );
    }
    if m.square != r.square {
        return Err(format!(
            "{}: the manifest of square {}, not {}",
            r.path, m.square, r.square
        ));
    }
    let sq = Square::parse(&m.square).ok_or("not a square")?;
    let outside = |what: &str| format!("{}: {what} lies outside square {}", r.path, m.square);
    for b in &m.blocks {
        check_path(&b.path)?;
        match GridBlock::parse(&b.name) {
            Some(n) if Square::of_block(&n) == sq => {}
            _ => return Err(outside(&b.name)),
        }
    }
    for t in &m.tiles {
        check_path(&t.path)?;
        match GridTile::parse(&t.name) {
            Some(n) if Square::of_tile(&n) == sq => {}
            _ => return Err(outside(&t.name)),
        }
    }
    for l in &m.lod {
        check_path(&l.path)?;
        match LodName::parse(&l.name) {
            Some(n) if Square::of_lod(&n) == sq && n.path() == l.path => {}
            _ => return Err(outside(&l.name)),
        }
    }
    for n in &m.names {
        check_path(&n.path)?;
        if n.square != m.square {
            return Err(outside(&format!("the names of {}", n.square)));
        }
    }
    Ok(m)
}

/// The manifests a set of files needs, for a region download or an
/// update: the block manifests whose square holds one of `squares`.
pub fn manifests_for<'a>(
    root: &'a RootManifest,
    squares: &BTreeSet<Square>,
) -> Vec<&'a ManifestRef> {
    root.manifests
        .iter()
        .filter(|m| Square::parse(&m.square).is_some_and(|s| squares.contains(&s)))
        .collect()
}

/// The files that differ between two versions' block manifests (by path
/// and SHA-256): what a client on `old` fetches to ride `new` (spec 4.7.4
/// *Multiplayer*: only the changed tiles). Unchanged squares (the same
/// manifest hash) are skipped without reading.
pub fn changed_files(old: &[BlockManifest], new: &[BlockManifest]) -> Vec<(String, Sha256Hash)> {
    let had: BTreeSet<Sha256Hash> = old
        .iter()
        .flat_map(|m| {
            m.blocks
                .iter()
                .map(|b| b.sha256)
                .chain(m.tiles.iter().map(|t| t.sha256))
                .chain(m.lod.iter().map(|l| l.sha256))
        })
        .collect();
    let mut out = Vec::new();
    for m in new {
        for (p, s) in m
            .blocks
            .iter()
            .map(|b| (&b.path, b.sha256))
            .chain(m.tiles.iter().map(|t| (&t.path, t.sha256)))
            .chain(m.lod.iter().map(|l| (&l.path, l.sha256)))
        {
            if !had.contains(&s) {
                out.push((p.clone(), s));
            }
        }
    }
    out
}
