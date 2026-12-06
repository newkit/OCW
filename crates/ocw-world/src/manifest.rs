//! Package manifests and signatures (spec §4.7, §12).
//!
//! A world package travels with a **manifest**: who built it (id, region
//! name, version, creation time, generator, format), where its data comes
//! from (attributions: © OpenStreetMap contributors / ODbL, the DEM), and
//! the size and SHA-256 of each file and of each tile-sized chunk of it
//! (header, every tile, every section), so a client can fetch single tiles
//! with HTTP range requests and still verify them.
//!
//! **Key hierarchy:** an offline **root key** signs **signing keys** with
//! a validity period ([`SigningKeyCert`]); a signing key signs manifests.
//! The client ships only the root public keys ([`TrustStore`]). A manifest
//! is accepted when
//!
//! 1. its signing key certificate is signed by a trusted root,
//! 2. neither the signing key nor the root is revoked,
//! 3. the manifest signature matches the signing key,
//! 4. the manifest was created within the signing key's validity period
//!    (so a cached package stays valid offline after the key expires, and
//!    an expired key cannot sign new packages), and not in the future
//!    (beyond [`MAX_CLOCK_SKEW_S`]),
//! 5. the files match their size and SHA-256.
//!
//! **File format:** JSON. The signed part is kept as raw bytes
//! (`"signed": {...}`) and signatures cover exactly those bytes, prefixed
//! with a context string per kind ([`MANIFEST_CONTEXT`],
//! [`SIGNING_KEY_CONTEXT`]), so no canonical JSON is needed and fields
//! added later never break old signatures.
//!
//! ```text
//! {
//!   "signed": { "format": 1, "id": "europe/liechtenstein", "version": 3, ... },
//!   "signature": {
//!     "key": { "signed": { "kind": "ocw-signing-key", "public_key": ..., "root_key_id": ...,
//!                          "valid_from_unix_s": ..., "valid_until_unix_s": ... },
//!              "signature": "<root signature, hex>" },
//!     "signature": "<signing key signature, hex>"
//!   }
//! }
//! ```
//!
//! Everything here is pure (no clock, files or randomness: callers pass
//! the time and the key seeds), so it builds for `wasm32-unknown-unknown`.

use std::fmt;

use ed25519_dalek::{Signature, Signer as _, SigningKey, VerifyingKey};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};

/// Layout version of the manifest (`"format"`).
pub const MANIFEST_FORMAT: u32 = 1;
/// Prefix of the bytes a manifest signature covers.
pub const MANIFEST_CONTEXT: &[u8] = b"OCW world package manifest v1\0";
/// Prefix of the bytes a signing key certificate signature covers.
pub const SIGNING_KEY_CONTEXT: &[u8] = b"OCW signing key v1\0";
/// How far a manifest's creation time may lie in the future (clock skew).
pub const MAX_CLOCK_SKEW_S: i64 = 86_400;

const KIND_SIGNING_KEY: &str = "ocw-signing-key";
const KIND_ROOT_PUBLIC: &str = "ocw-root-public-key";
const KIND_ROOT_SECRET: &str = "ocw-root-secret-key";
const KIND_SIGNING_SECRET: &str = "ocw-signing-secret-key";

/// Fixed-size bytes, written as lower-case hex in JSON and `Display`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Hex<const N: usize>(pub [u8; N]);

/// SHA-256 of a file or chunk.
pub type Sha256Hash = Hex<32>;
/// Short key id: the first 8 bytes of the SHA-256 of the public key.
pub type KeyId = Hex<8>;

impl<const N: usize> Hex<N> {
    pub fn parse(s: &str) -> Result<Self, String> {
        let s = s.trim();
        if s.len() != 2 * N || !s.is_ascii() {
            return Err(format!("expected {} hex digits", 2 * N));
        }
        let mut out = [0u8; N];
        for (i, b) in out.iter_mut().enumerate() {
            *b = u8::from_str_radix(&s[2 * i..2 * i + 2], 16)
                .map_err(|_| format!("not hex: {s}"))?;
        }
        Ok(Self(out))
    }
}

impl<const N: usize> fmt::Display for Hex<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for b in &self.0 {
            write!(f, "{b:02x}")?;
        }
        Ok(())
    }
}

impl<const N: usize> fmt::Debug for Hex<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl<const N: usize> Serialize for Hex<N> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}

impl<'de, const N: usize> Deserialize<'de> for Hex<N> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Self::parse(&s).map_err(serde::de::Error::custom)
    }
}

/// SHA-256 of `bytes` (the content hash of a package file).
pub fn sha256(bytes: &[u8]) -> Sha256Hash {
    Hex(Sha256::digest(bytes).into())
}

/// Key id of an Ed25519 public key.
pub fn key_id(public_key: &[u8; 32]) -> KeyId {
    let h = sha256(public_key);
    let mut id = [0; 8];
    id.copy_from_slice(&h.0[..8]);
    Hex(id)
}

/// The fingerprint of an Ed25519 public key (spec §4.7, *user keys*): the
/// SHA-256 of its 32 raw bytes, shown as 16 groups of four upper-case hex
/// digits (`3F2A 9C11 …`). Stable for a key and the same in every app, so
/// two people can compare it digit by digit; the key id is its first 16
/// hex digits (the first four groups).
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Fingerprint(pub [u8; 32]);

/// Groups of a fingerprint.
pub const FINGERPRINT_GROUPS: usize = 16;
const GROUP_DIGITS: usize = 4;

impl Fingerprint {
    /// The fingerprint of `public_key`.
    pub fn of(public_key: &[u8; 32]) -> Self {
        Self(sha256(public_key).0)
    }

    /// The 16 groups of four hex digits.
    pub fn groups(&self) -> Vec<String> {
        let hex: String = self.0.iter().map(|b| format!("{b:02X}")).collect();
        hex.as_bytes()
            .chunks(GROUP_DIGITS)
            .map(|c| String::from_utf8_lossy(c).into_owned())
            .collect()
    }

    /// The fingerprint in lines of `per_line` groups (the dialog: two
    /// lines of eight).
    pub fn lines(&self, per_line: usize) -> Vec<String> {
        self.groups()
            .chunks(per_line.max(1))
            .map(|g| g.join(" "))
            .collect()
    }

    /// The short form: the first eight groups and an ellipsis (lists; the
    /// full form where a key is trusted).
    pub fn short(&self) -> String {
        format!("{} ...", self.groups()[..8].join(" "))
    }

    /// The key id of the same key (the first 8 bytes).
    pub fn key_id(&self) -> KeyId {
        let mut id = [0; 8];
        id.copy_from_slice(&self.0[..8]);
        Hex(id)
    }

    /// Lower-case hex, no spaces (what [`Self::matches`] compares with).
    pub fn hex(&self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// Whether `text` names this fingerprint: its hex digits (spaces,
    /// colons and case ignored), all 64 or a prefix of at least 8.
    pub fn matches(&self, text: &str) -> bool {
        normalize_fingerprint(text).is_some_and(|t| self.hex().starts_with(&t))
    }
}

/// The hex digits of a typed fingerprint (lower case), if it has 8 to 64
/// of them and nothing but hex digits, spaces, colons, dashes and dots.
pub fn normalize_fingerprint(text: &str) -> Option<String> {
    let t: String = text
        .chars()
        .filter(|c| !matches!(c, ' ' | ':' | '-' | '.' | '\u{2026}'))
        .collect::<String>()
        .to_ascii_lowercase();
    (t.len() >= 8 && t.len() <= 64 && t.chars().all(|c| c.is_ascii_hexdigit())).then_some(t)
}

impl fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.groups().join(" "))
    }
}

impl fmt::Debug for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// A data source and the notice it requires (spec §13).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attribution {
    /// What the data is, e.g. "OpenStreetMap".
    pub source: String,
    /// SPDX-like licence name, e.g. "ODbL-1.0".
    pub licence: String,
    /// Text to show on the credits screen.
    pub notice: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

impl Attribution {
    /// OpenStreetMap: the road graph is a Derivative Database under ODbL,
    /// the rendered world a Produced Work that needs the notice (spec §13).
    pub fn openstreetmap() -> Self {
        Self {
            source: "OpenStreetMap".into(),
            licence: "ODbL-1.0".into(),
            notice: "© OpenStreetMap contributors. The road graph in this package (section GRPH) \
                     is a Derivative Database under the Open Database License 1.0 and is offered \
                     for download alongside the package."
                .into(),
            url: Some("https://www.openstreetmap.org/copyright".into()),
        }
    }

    /// SRTM elevation data (NASA / USGS, public domain).
    pub fn srtm() -> Self {
        Self {
            source: "SRTM elevation data".into(),
            licence: "public-domain".into(),
            notice: "Elevation: SRTM, courtesy of NASA / USGS".into(),
            url: Some("https://www.usgs.gov/centers/eros".into()),
        }
    }
}

/// A byte range of a file with its own hash (one tile, the header, one
/// section), for range requests (spec §4.7: streaming in tile chunks).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chunk {
    /// `header`, `tile X,Z`, `sections` (the section count) or `section TAG`.
    pub name: String,
    pub offset: u64,
    pub size: u64,
    pub sha256: Sha256Hash,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    /// File name next to the manifest (no directories).
    pub path: String,
    pub size: u64,
    pub sha256: Sha256Hash,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chunks: Vec<Chunk>,
}

/// What a manifest says about a package (the signed part).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    /// [`MANIFEST_FORMAT`].
    pub format: u32,
    /// Package id: lower-case path segments, e.g. `europe/liechtenstein`
    /// ([`validate_id`]); with `version` the key of the cache.
    pub id: String,
    /// Region name for people.
    pub name: String,
    /// Build number; a rebuild of the same id gets a higher one.
    pub version: u64,
    /// Seconds since the Unix epoch.
    pub created_unix_s: i64,
    /// Tool and version that built the package, e.g. `world-builder 0.1.0`.
    pub generator: String,
    /// Binary format of the package file (its magic, e.g. `OCWPKG02`).
    pub package_format: String,
    pub attribution: Vec<Attribution>,
    pub files: Vec<FileEntry>,
    /// The region box of the package (from its `REGN` section), so a
    /// client finds installed neighbours without reading every package
    /// (spec §2.2.2). Absent in older manifests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<Bounds>,
    /// The world patches the package was built with (spec 14 Phase 16,
    /// 16C *Licences*, 16H Q9): each its own file next to the package
    /// (`<package>.ocwpatch`), named with its SHA-256 so the ODbL offer of
    /// the changes can be checked. Not part of [`Manifest::files`]: a
    /// client never needs it to ride, and a missing or changed patch file
    /// is only reported (by `world-builder` and the release script), never
    /// a load failure. Absent in older manifests and ignored by older
    /// readers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub patches: Vec<PatchFile>,
    /// The package's build recipe (spec 14 Phase 16, 16H Q17 (a):
    /// `<package>.recipe.toml` next to it, `ocw_world::recipe`), recorded
    /// like the patches: its name, size and SHA-256, so OCW Studio runs
    /// the steps the package was built with. Not part of
    /// [`Manifest::files`]; a missing or changed recipe is reported, never
    /// a load failure. Absent in older manifests and ignored by older
    /// readers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipe: Option<PatchFile>,
}

/// A world patch file recorded in a manifest ([`Manifest::patches`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchFile {
    /// File name next to the manifest (no directories).
    pub path: String,
    pub size: u64,
    pub sha256: Sha256Hash,
}

/// What lies next to a package where its manifest records a patch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PatchStatus {
    /// The file is there with the recorded SHA-256.
    Same,
    /// No such file.
    Missing,
    /// A file with another content (edited after the build).
    Changed { size: u64, sha256: Sha256Hash },
}

impl PatchFile {
    /// The record of a patch file `path` with content `bytes`.
    pub fn of(path: &str, bytes: &[u8]) -> Result<Self, String> {
        validate_file_name(path)?;
        Ok(Self {
            path: path.into(),
            size: bytes.len() as u64,
            sha256: sha256(bytes),
        })
    }

    /// Compares the file found next to the package (`None`: not there).
    pub fn status(&self, found: Option<&[u8]>) -> PatchStatus {
        match found {
            None => PatchStatus::Missing,
            Some(b) if b.len() as u64 == self.size && sha256(b) == self.sha256 => PatchStatus::Same,
            Some(b) => PatchStatus::Changed {
                size: b.len() as u64,
                sha256: sha256(b),
            },
        }
    }

    /// A report line for `status` (the build and publish reports).
    pub fn describe(&self, status: &PatchStatus) -> String {
        match status {
            PatchStatus::Same => format!("patch {}: OK (sha256 {})", self.path, self.sha256),
            PatchStatus::Missing => format!(
                "patch {}: MISSING next to the package (the manifest records sha256 {}): the ODbL offer of the changes is incomplete",
                self.path, self.sha256
            ),
            PatchStatus::Changed { sha256, .. } => format!(
                "patch {}: CHANGED since the build (sha256 {sha256}, the package was built with {}): rebuild the package with it, or put the patch it was built with back",
                self.path, self.sha256
            ),
        }
    }
}

/// A latitude / longitude box in degrees.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Bounds {
    pub south: f64,
    pub west: f64,
    pub north: f64,
    pub east: f64,
}

// Bounds come from finite coordinates (never NaN), so equality is total.
impl Eq for Bounds {}

impl Bounds {
    pub fn region(&self) -> crate::region::PackageRegion {
        crate::region::PackageRegion::bbox(self.south, self.west, self.north, self.east)
    }
}

/// Id, version and content hash of a package: what client and server
/// compare to know they ride the same world (and its stable edge IDs).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PackageIdentity {
    pub id: String,
    pub version: u64,
    /// SHA-256 of the package file.
    pub content_hash: Sha256Hash,
}

impl PackageIdentity {
    /// A package without a manifest (a local build): id `local/<name>`,
    /// version 0; the content hash still tells builds apart.
    pub fn local(name: &str, bytes: &[u8]) -> Self {
        Self::local_hashed(name, sha256(bytes))
    }

    /// [`PackageIdentity::local`] of a file whose hash is known (a package
    /// streamed from its file, spec 4.7.4 S-1).
    pub fn local_hashed(name: &str, content_hash: Sha256Hash) -> Self {
        let slug: String = name
            .to_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let slug = slug.trim_matches('-');
        Self {
            id: format!("local/{}", if slug.is_empty() { "world" } else { slug }),
            version: 0,
            content_hash,
        }
    }
}

impl fmt::Display for PackageIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}@{} ({})",
            self.id,
            self.version,
            &self.content_hash.to_string()[..16]
        )
    }
}

/// Package ids: 1–8 segments of `[a-z0-9_-]` separated by `/`, at most
/// 128 bytes (they become cache directories, so no `.`, `..` or `\`).
pub fn validate_id(id: &str) -> Result<(), String> {
    let ok = !id.is_empty()
        && id.len() <= 128
        && id.split('/').count() <= 8
        && id.split('/').all(|s| {
            !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
        });
    if ok {
        Ok(())
    } else {
        Err(format!(
            "bad package id {id:?}: use lower-case segments of a-z, 0-9, - and _ separated by / (e.g. europe/liechtenstein)"
        ))
    }
}

/// File names in a manifest: one plain name (no directories, not hidden).
fn validate_file_name(path: &str) -> Result<(), String> {
    let ok = !path.is_empty()
        && path.len() <= 255
        && !path.starts_with('.')
        && !path.contains(['/', '\\', ':', '\0']);
    if ok {
        Ok(())
    } else {
        Err(format!("bad file name in manifest: {path:?}"))
    }
}

impl Manifest {
    /// A manifest without files yet; add them with [`Manifest::add_file`].
    pub fn new(
        id: &str,
        name: &str,
        version: u64,
        created_unix_s: i64,
        generator: &str,
        attribution: Vec<Attribution>,
    ) -> Result<Self, String> {
        validate_id(id)?;
        Ok(Self {
            format: MANIFEST_FORMAT,
            id: id.into(),
            name: name.into(),
            version,
            created_unix_s,
            generator: generator.into(),
            package_format: String::new(),
            attribution,
            files: Vec::new(),
            bounds: None,
            patches: Vec::new(),
            recipe: None,
        })
    }

    /// Adds (or replaces) a file. A world package file (`OCWPKG..`) gets
    /// its chunks listed and sets [`Manifest::package_format`].
    pub fn add_file(&mut self, path: &str, bytes: &[u8]) -> Result<(), String> {
        validate_file_name(path)?;
        let mut chunks = Vec::new();
        if bytes.starts_with(b"OCWPKG") {
            for (name, range) in package_chunks(bytes)? {
                chunks.push(Chunk {
                    name,
                    offset: range.start as u64,
                    size: (range.end - range.start) as u64,
                    sha256: sha256(&bytes[range]),
                });
            }
            if self.package_format.is_empty() {
                self.package_format = String::from_utf8_lossy(&bytes[..8]).into_owned();
            }
            if let Some(region) = chunks
                .iter()
                .find(|c| c.name == "section REGN")
                .and_then(|c| bytes.get(c.offset as usize + 12..(c.offset + c.size) as usize))
                .and_then(|payload| crate::region::read_region(payload).ok())
            {
                self.bounds = Some(Bounds {
                    south: region.south,
                    west: region.west,
                    north: region.north,
                    east: region.east,
                });
            }
        }
        let entry = FileEntry {
            path: path.into(),
            size: bytes.len() as u64,
            sha256: sha256(bytes),
            chunks,
        };
        match self.files.iter_mut().find(|f| f.path == path) {
            Some(f) => *f = entry,
            None => self.files.push(entry),
        }
        Ok(())
    }

    pub fn package_id(&self) -> &str {
        &self.id
    }

    /// The world package file (the first `OCWPKG` file, else the first).
    pub fn package_file(&self) -> Option<&FileEntry> {
        self.files
            .iter()
            .find(|f| !f.chunks.is_empty())
            .or(self.files.first())
    }

    /// SHA-256 of the package file.
    pub fn content_hash(&self) -> Option<Sha256Hash> {
        self.package_file().map(|f| f.sha256)
    }

    pub fn identity(&self) -> Option<PackageIdentity> {
        Some(PackageIdentity {
            id: self.id.clone(),
            version: self.version,
            content_hash: self.content_hash()?,
        })
    }

    pub fn file(&self, path: &str) -> Option<&FileEntry> {
        self.files.iter().find(|f| f.path == path)
    }

    /// Checks a file's size and hash.
    pub fn verify_file(&self, path: &str, bytes: &[u8]) -> Result<(), VerifyError> {
        let f = self
            .file(path)
            .ok_or_else(|| VerifyError::MissingFile(path.into()))?;
        if f.size != bytes.len() as u64 {
            return Err(VerifyError::SizeMismatch {
                path: path.into(),
                expected: f.size,
                actual: bytes.len() as u64,
            });
        }
        if sha256(bytes) != f.sha256 {
            return Err(VerifyError::HashMismatch(path.into()));
        }
        Ok(())
    }

    /// Checks one chunk fetched on its own (a range request).
    pub fn verify_chunk(&self, path: &str, chunk: &str, bytes: &[u8]) -> Result<(), VerifyError> {
        let f = self
            .file(path)
            .ok_or_else(|| VerifyError::MissingFile(path.into()))?;
        let c = f
            .chunks
            .iter()
            .find(|c| c.name == chunk)
            .ok_or_else(|| VerifyError::MissingFile(format!("{path}: {chunk}")))?;
        if c.size != bytes.len() as u64 || sha256(bytes) != c.sha256 {
            return Err(VerifyError::HashMismatch(format!("{path}: {chunk}")));
        }
        Ok(())
    }

    fn check(&self) -> Result<(), VerifyError> {
        if self.format != MANIFEST_FORMAT {
            return Err(VerifyError::Malformed(format!(
                "manifest format {} is not supported (this build reads {MANIFEST_FORMAT}); please update",
                self.format
            )));
        }
        validate_id(&self.id).map_err(VerifyError::Malformed)?;
        for f in &self.files {
            validate_file_name(&f.path).map_err(VerifyError::Malformed)?;
        }
        if self.files.is_empty() {
            return Err(VerifyError::Malformed("manifest lists no files".into()));
        }
        Ok(())
    }
}

/// Splits a world package file into its chunks: `header` (up to the tile
/// count), `tile X,Z` per tile, then for version 2 `sections` (the section
/// count) and `section TAG` per section. Together they cover the file.
pub fn package_chunks(bytes: &[u8]) -> Result<Vec<(String, std::ops::Range<usize>)>, String> {
    let mut r = Cursor { b: bytes, pos: 0 };
    let version = match r.take(8)? {
        b"OCWPKG01" => 1,
        b"OCWPKG02" => 2,
        _ => return Err("not an OCW world package (OCWPKG01/02)".into()),
    };
    let name_len = r.u32()?;
    r.skip(name_len)?;
    r.skip(16 + 4)?; // origin, tile size
    let samples = r.u32()?;
    let tiles = r.u32()?;
    let mut out = vec![("header".to_string(), 0..r.pos)];
    let heights = samples
        .checked_mul(samples)
        .and_then(|n| n.checked_mul(4))
        .ok_or("tile grid too large")?;
    for _ in 0..tiles {
        let start = r.pos;
        let x = r.u32()? as i32;
        let z = r.u32()? as i32;
        r.skip(heights)?;
        for _ in 0..r.u32()? {
            r.skip(1 + 4)?; // class, width
            let pts = r.u32()?;
            r.skip(pts.checked_mul(12).ok_or("road too long")?)?;
        }
        out.push((format!("tile {x},{z}"), start..r.pos));
    }
    if version >= 2 {
        let start = r.pos;
        let sections = r.u32()?;
        out.push(("sections".into(), start..r.pos));
        for _ in 0..sections {
            let start = r.pos;
            r.skip(4)?;
            let tag = String::from_utf8_lossy(&bytes[start..start + 4]).into_owned();
            let len = u64::from_le_bytes(r.take(8)?.try_into().expect("8 bytes"));
            r.skip(usize::try_from(len).map_err(|_| "section too large")?)?;
            let mut name = format!("section {tag}");
            let mut n = 2;
            while out.iter().any(|(c, _)| *c == name) {
                name = format!("section {tag}#{n}");
                n += 1;
            }
            out.push((name, start..r.pos));
        }
    }
    if r.pos != bytes.len() {
        return Err("trailing bytes after the last tile or section".into());
    }
    Ok(out)
}

struct Cursor<'a> {
    b: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self.pos.checked_add(n).ok_or("package truncated")?;
        let s = self.b.get(self.pos..end).ok_or("package truncated")?;
        self.pos = end;
        Ok(s)
    }
    fn skip(&mut self, n: usize) -> Result<(), String> {
        self.take(n).map(|_| ())
    }
    fn u32(&mut self) -> Result<usize, String> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().expect("4 bytes")) as usize)
    }
}

/// Why a manifest or package was not accepted.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum VerifyError {
    #[error("malformed manifest: {0}")]
    Malformed(String),
    #[error("the package is not signed")]
    Unsigned,
    #[error("signed by an unknown root key {0}")]
    UnknownRoot(KeyId),
    /// Intact and correctly signed by the key that came with it (a user's
    /// own key, spec §4.7 *user keys*), but nobody here trusts that key:
    /// the apps ask (the trust dialog), nothing loads it silently.
    #[error(
        "signed by a user key you have not trusted (key {0}); check its fingerprint with its owner and trust it first"
    )]
    UntrustedKey(KeyId),
    #[error("key {0} is revoked")]
    Revoked(KeyId),
    #[error(
        "signing key {key} was not valid when the package was created ({created_unix_s}; valid {from_unix_s}..{until_unix_s})"
    )]
    KeyNotValid {
        key: KeyId,
        created_unix_s: i64,
        from_unix_s: i64,
        until_unix_s: i64,
    },
    #[error("the package claims to be created in the future ({created_unix_s} > now {now_unix_s})")]
    FromTheFuture {
        created_unix_s: i64,
        now_unix_s: i64,
    },
    #[error("invalid signature on the {0}")]
    BadSignature(&'static str),
    #[error("{0}: listed in the manifest but missing")]
    MissingFile(String),
    #[error("{path}: {actual} bytes, the manifest says {expected}")]
    SizeMismatch {
        path: String,
        expected: u64,
        actual: u64,
    },
    #[error("{0}: SHA-256 does not match the manifest")]
    HashMismatch(String),
}

impl VerifyError {
    /// The data was changed or damaged (or a key revoked): always refused,
    /// whatever the unsigned-package policy says.
    pub fn is_integrity_failure(&self) -> bool {
        !self.is_trust_failure()
    }

    /// Intact, but not vouched for by a trusted key (unsigned, unknown
    /// root, outside the key's validity): refused or warned about by policy.
    pub fn is_trust_failure(&self) -> bool {
        matches!(
            self,
            Self::Unsigned
                | Self::UnknownRoot(_)
                | Self::UntrustedKey(_)
                | Self::KeyNotValid { .. }
                | Self::FromTheFuture { .. }
        )
    }
}

impl VerifyError {
    /// Loading needs the user's consent (the trust dialog), whatever the
    /// unsigned-package policy says ([`apply_policy`] never lets it pass).
    pub fn needs_consent(&self) -> bool {
        matches!(self, Self::UntrustedKey(_))
    }
}

/// A root public key the client trusts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RootKey {
    /// `ocw-root-public-key`.
    pub kind: String,
    pub name: String,
    pub key_id: KeyId,
    pub public_key: Hex<32>,
    /// Development root: trusted only by development builds (spec §12).
    #[serde(default)]
    pub dev_only: bool,
    /// A user's key the user trusted (spec §4.7 *user keys*): packages it
    /// signs are *unofficial*. Never read from or written to a key file –
    /// only the user key store sets it.
    #[serde(skip)]
    pub user: bool,
}

impl RootKey {
    /// Parses a root public key file and checks its key id.
    pub fn parse(json: &str) -> Result<Self, String> {
        let k: Self = serde_json::from_str(json).map_err(|e| e.to_string())?;
        if k.kind != KIND_ROOT_PUBLIC {
            return Err(format!("not a root public key ({:?})", k.kind));
        }
        if key_id(&k.public_key.0) != k.key_id {
            return Err("key id does not match the public key".into());
        }
        VerifyingKey::from_bytes(&k.public_key.0).map_err(|e| e.to_string())?;
        Ok(k)
    }

    /// The same checks on an already parsed key (one embedded in a
    /// manifest).
    pub fn check(&self) -> Result<(), String> {
        if self.kind != KIND_ROOT_PUBLIC {
            return Err(format!("not a root public key ({:?})", self.kind));
        }
        if key_id(&self.public_key.0) != self.key_id {
            return Err("key id does not match the public key".into());
        }
        VerifyingKey::from_bytes(&self.public_key.0).map_err(|e| e.to_string())?;
        Ok(())
    }

    /// A root public key from its 32 bytes (`world trust add HEX`).
    pub fn from_public(name: &str, public_key: [u8; 32]) -> Result<Self, String> {
        let k = Self {
            kind: KIND_ROOT_PUBLIC.into(),
            name: name.into(),
            key_id: key_id(&public_key),
            public_key: Hex(public_key),
            dev_only: false,
            user: false,
        };
        k.check()?;
        Ok(k)
    }

    /// Its fingerprint (spec §4.7 *user keys*).
    pub fn fingerprint(&self) -> Fingerprint {
        Fingerprint::of(&self.public_key.0)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("serializable") + "\n"
    }
}

/// The root keys a client trusts, and revoked keys (roots or signing keys).
#[derive(Debug, Clone, Default)]
pub struct TrustStore {
    pub roots: Vec<RootKey>,
    pub revoked: Vec<KeyId>,
}

impl TrustStore {
    pub fn new(roots: impl IntoIterator<Item = RootKey>) -> Self {
        Self {
            roots: roots.into_iter().collect(),
            revoked: Vec::new(),
        }
    }

    pub fn root(&self, id: KeyId) -> Option<&RootKey> {
        self.roots.iter().find(|r| r.key_id == id)
    }
}

/// What a signing key certificate states (signed by a root key).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SigningKeyClaims {
    /// `ocw-signing-key`.
    pub kind: String,
    pub name: String,
    pub key_id: KeyId,
    pub public_key: Hex<32>,
    pub root_key_id: KeyId,
    pub valid_from_unix_s: i64,
    pub valid_until_unix_s: i64,
}

/// A signing key's public part and validity, signed by a root key.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SigningKeyCert {
    signed: Box<RawValue>,
    signature: Hex<64>,
}

impl SigningKeyCert {
    pub fn claims(&self) -> Result<SigningKeyClaims, VerifyError> {
        let c: SigningKeyClaims = serde_json::from_str(self.signed.get())
            .map_err(|e| VerifyError::Malformed(format!("signing key: {e}")))?;
        if c.kind != KIND_SIGNING_KEY || key_id(&c.public_key.0) != c.key_id {
            return Err(VerifyError::Malformed("signing key certificate".into()));
        }
        Ok(c)
    }

    /// Checks the root's signature; returns the claims and the root.
    fn verify<'a>(
        &self,
        trust: &'a TrustStore,
    ) -> Result<(SigningKeyClaims, &'a RootKey), VerifyError> {
        let c = self.claims()?;
        let root = trust
            .root(c.root_key_id)
            .ok_or(VerifyError::UnknownRoot(c.root_key_id))?;
        verify(
            &root.public_key,
            SIGNING_KEY_CONTEXT,
            self.signed.get(),
            &self.signature,
        )
        .map_err(|_| VerifyError::BadSignature("signing key certificate"))?;
        Ok((c, root))
    }
}

fn verify(public: &Hex<32>, context: &[u8], raw: &str, sig: &Hex<64>) -> Result<(), ()> {
    let key = VerifyingKey::from_bytes(&public.0).map_err(|_| ())?;
    let msg = [context, raw.as_bytes()].concat();
    key.verify_strict(&msg, &Signature::from_bytes(&sig.0))
        .map_err(|_| ())
}

fn sign(key: &SigningKey, context: &[u8], raw: &str) -> Hex<64> {
    Hex(key.sign(&[context, raw.as_bytes()].concat()).to_bytes())
}

fn raw_json(value: &impl Serialize) -> Box<RawValue> {
    RawValue::from_string(serde_json::to_string_pretty(value).expect("serializable"))
        .expect("valid JSON")
}

#[derive(Serialize, Deserialize)]
struct RootSecretFile {
    kind: String,
    name: String,
    key_id: KeyId,
    public_key: Hex<32>,
    secret_key: Hex<32>,
}

/// The offline root key pair.
pub struct RootKeyPair {
    pub name: String,
    key: SigningKey,
}

impl RootKeyPair {
    /// From 32 random bytes (the caller provides the randomness).
    pub fn from_seed(name: &str, seed: [u8; 32]) -> Self {
        Self {
            name: name.into(),
            key: SigningKey::from_bytes(&seed),
        }
    }

    pub fn public(&self) -> RootKey {
        let public_key = Hex(self.key.verifying_key().to_bytes());
        RootKey {
            kind: KIND_ROOT_PUBLIC.into(),
            name: self.name.clone(),
            key_id: key_id(&public_key.0),
            public_key,
            dev_only: false,
            user: false,
        }
    }

    /// Signs a signing key's public key for the given validity period.
    pub fn certify(
        &self,
        name: &str,
        public_key: [u8; 32],
        valid_from_unix_s: i64,
        valid_until_unix_s: i64,
    ) -> SigningKeyCert {
        let claims = SigningKeyClaims {
            kind: KIND_SIGNING_KEY.into(),
            name: name.into(),
            key_id: key_id(&public_key),
            public_key: Hex(public_key),
            root_key_id: self.public().key_id,
            valid_from_unix_s,
            valid_until_unix_s,
        };
        let signed = raw_json(&claims);
        let signature = sign(&self.key, SIGNING_KEY_CONTEXT, signed.get());
        SigningKeyCert { signed, signature }
    }

    /// The secret key file (keep it offline, readable only by its owner).
    pub fn to_json(&self) -> String {
        let p = self.public();
        let f = RootSecretFile {
            kind: KIND_ROOT_SECRET.into(),
            name: self.name.clone(),
            key_id: p.key_id,
            public_key: p.public_key,
            secret_key: Hex(self.key.to_bytes()),
        };
        serde_json::to_string_pretty(&f).expect("serializable") + "\n"
    }

    pub fn from_json(json: &str) -> Result<Self, String> {
        let f: RootSecretFile = serde_json::from_str(json).map_err(|e| e.to_string())?;
        if f.kind != KIND_ROOT_SECRET {
            return Err(format!("not a root secret key ({:?})", f.kind));
        }
        let k = Self::from_seed(&f.name, f.secret_key.0);
        if k.public().public_key != f.public_key {
            return Err("secret and public key do not match".into());
        }
        Ok(k)
    }
}

#[derive(Serialize, Deserialize)]
struct SigningSecretFile {
    kind: String,
    secret_key: Hex<32>,
    certificate: SigningKeyCert,
    /// The root's public key, for a user's key (spec §4.7 *user keys*):
    /// manifests signed with it carry the root so others can check the
    /// signature and the fingerprint before they trust it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    root: Option<RootKey>,
}

/// An online signing key with its root-signed certificate.
pub struct SigningKeyPair {
    key: SigningKey,
    pub cert: SigningKeyCert,
    /// Embedded in every manifest it signs (a user's key; official keys
    /// leave it out: clients ship their roots).
    pub root: Option<RootKey>,
}

impl SigningKeyPair {
    /// The public key of the signing key from `seed` (to certify it).
    pub fn public_key_of(seed: [u8; 32]) -> [u8; 32] {
        SigningKey::from_bytes(&seed).verifying_key().to_bytes()
    }

    pub fn new(seed: [u8; 32], cert: SigningKeyCert) -> Result<Self, String> {
        let key = SigningKey::from_bytes(&seed);
        let claims = cert.claims().map_err(|e| e.to_string())?;
        if claims.public_key.0 != key.verifying_key().to_bytes() {
            return Err("the certificate is for another key".into());
        }
        Ok(Self {
            key,
            cert,
            root: None,
        })
    }

    /// Embeds `root` (the root that certified this key) in the manifests
    /// it signs: a user's key, shared without a trusted root (spec §4.7).
    pub fn with_root(mut self, root: RootKey) -> Result<Self, String> {
        root.check()?;
        if self.claims().root_key_id != root.key_id {
            return Err("this signing key was certified by another root".into());
        }
        self.cert
            .verify(&TrustStore::new([root.clone()]))
            .map_err(|e| e.to_string())?;
        self.root = Some(root);
        Ok(self)
    }

    pub fn claims(&self) -> SigningKeyClaims {
        self.cert.claims().expect("checked in new")
    }

    pub fn to_json(&self) -> String {
        let f = SigningSecretFile {
            kind: KIND_SIGNING_SECRET.into(),
            secret_key: Hex(self.key.to_bytes()),
            certificate: self.cert.clone(),
            root: self.root.clone(),
        };
        serde_json::to_string_pretty(&f).expect("serializable") + "\n"
    }

    pub fn from_json(json: &str) -> Result<Self, String> {
        let f: SigningSecretFile = serde_json::from_str(json).map_err(|e| e.to_string())?;
        if f.kind != KIND_SIGNING_SECRET {
            return Err(format!("not a signing secret key ({:?})", f.kind));
        }
        let k = Self::new(f.secret_key.0, f.certificate)?;
        match f.root {
            Some(r) => k.with_root(r),
            None => Ok(k),
        }
    }

    /// Signs another kind of document under its own `context` (a ride
    /// credit of a game server, spec 14 Phase 4, 4O Q19): the same chain
    /// as a manifest, checked with [`SignedDocument::verify`].
    pub fn sign_document(&self, context: &[u8], value: &impl Serialize) -> SignedDocument {
        let signed = raw_json(value);
        let signature = sign(&self.key, context, signed.get());
        SignedDocument {
            key: self.cert.clone(),
            signed,
            signature,
        }
    }
}

/// A document other than a manifest signed by a certified signing key:
/// the signing key's certificate, the signed JSON as raw bytes and the
/// signature over them behind the document kind's context string.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignedDocument {
    pub key: SigningKeyCert,
    signed: Box<RawValue>,
    signature: Hex<64>,
}

impl SignedDocument {
    /// The signed JSON (parse it after [`Self::verify`]).
    pub fn signed_json(&self) -> &str {
        self.signed.get()
    }

    /// Checks the chain: the certificate signed by a root of `trust`,
    /// neither key revoked, the document's signature by the signing key
    /// under `context`, and `issued_unix_s` (the time the document says it
    /// was signed) within the key's validity and not more than a day
    /// ahead of `now_unix_s`. Only the roots in `trust` count – a root
    /// that comes with a user's key is never trusted here.
    pub fn verify(
        &self,
        trust: &TrustStore,
        context: &[u8],
        issued_unix_s: i64,
        now_unix_s: i64,
    ) -> Result<SigningKeyClaims, VerifyError> {
        self.verify_signer(trust, context, issued_unix_s, now_unix_s)
            .map(|s| s.signing_key)
    }

    /// [`Self::verify`] with who vouched for the document (the root's name
    /// and flags beside the signing key's claims), as a manifest's check
    /// gives it – a grid's root manifest (spec 4.7.4 S-3c).
    pub fn verify_signer(
        &self,
        trust: &TrustStore,
        context: &[u8],
        issued_unix_s: i64,
        now_unix_s: i64,
    ) -> Result<Signer, VerifyError> {
        let (claims, root) = self.key.verify(trust)?;
        for id in [root.key_id, claims.key_id] {
            if trust.revoked.contains(&id) {
                return Err(VerifyError::Revoked(id));
            }
        }
        verify(
            &claims.public_key,
            context,
            self.signed.get(),
            &self.signature,
        )
        .map_err(|_| VerifyError::BadSignature("document"))?;
        if issued_unix_s < claims.valid_from_unix_s || issued_unix_s > claims.valid_until_unix_s {
            return Err(VerifyError::KeyNotValid {
                key: claims.key_id,
                created_unix_s: issued_unix_s,
                from_unix_s: claims.valid_from_unix_s,
                until_unix_s: claims.valid_until_unix_s,
            });
        }
        if issued_unix_s > now_unix_s.saturating_add(MAX_CLOCK_SKEW_S) {
            return Err(VerifyError::FromTheFuture {
                created_unix_s: issued_unix_s,
                now_unix_s,
            });
        }
        Ok(Signer {
            root_name: root.name.clone(),
            root_key_id: root.key_id,
            root_dev_only: root.dev_only,
            root_user: root.user,
            signing_key: claims,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ManifestSignature {
    key: SigningKeyCert,
    signature: Hex<64>,
    /// The signing key's root, embedded by a user's key (spec §4.7 *user
    /// keys*); older readers ignore it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    root: Option<RootKey>,
}

#[derive(Serialize, Deserialize)]
struct Envelope {
    signed: Box<RawValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    signature: Option<ManifestSignature>,
}

/// Who vouched for a manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signer {
    pub root_name: String,
    pub root_key_id: KeyId,
    pub root_dev_only: bool,
    /// A user key the user trusted (an *unofficial* package, spec §4.7).
    pub root_user: bool,
    pub signing_key: SigningKeyClaims,
}

/// A manifest as stored in its file: the signed bytes, their parsed
/// content and the signature (if any).
#[derive(Debug, Clone)]
pub struct SignedManifest {
    raw: Box<RawValue>,
    pub manifest: Manifest,
    signature: Option<ManifestSignature>,
}

impl SignedManifest {
    pub fn unsigned(manifest: &Manifest) -> Self {
        Self {
            raw: raw_json(manifest),
            manifest: manifest.clone(),
            signature: None,
        }
    }

    pub fn signed(manifest: &Manifest, key: &SigningKeyPair) -> Self {
        let raw = raw_json(manifest);
        let signature = Some(ManifestSignature {
            key: key.cert.clone(),
            signature: sign(&key.key, MANIFEST_CONTEXT, raw.get()),
            root: key.root.clone(),
        });
        Self {
            raw,
            manifest: manifest.clone(),
            signature,
        }
    }

    pub fn is_signed(&self) -> bool {
        self.signature.is_some()
    }

    /// The manifest file.
    pub fn to_json(&self) -> String {
        let e = Envelope {
            signed: self.raw.clone(),
            signature: self.signature.clone(),
        };
        serde_json::to_string_pretty(&e).expect("serializable") + "\n"
    }

    pub fn parse(json: &str) -> Result<Self, VerifyError> {
        let e: Envelope =
            serde_json::from_str(json).map_err(|e| VerifyError::Malformed(e.to_string()))?;
        let manifest: Manifest = serde_json::from_str(e.signed.get())
            .map_err(|e| VerifyError::Malformed(e.to_string()))?;
        manifest.check()?;
        Ok(Self {
            raw: e.signed,
            manifest,
            signature: e.signature,
        })
    }

    /// The signing key certificate's claims, without checking anything.
    pub fn signing_key(&self) -> Option<SigningKeyClaims> {
        self.signature.as_ref().and_then(|s| s.key.claims().ok())
    }

    /// The root public key that came with the signature (a user's key,
    /// spec §4.7), if it is well-formed and the one that certified the
    /// signing key. Not trusted by itself: see [`Self::verify_signature`].
    pub fn embedded_root(&self) -> Option<&RootKey> {
        let sig = self.signature.as_ref()?;
        let root = sig.root.as_ref()?;
        let claims = sig.key.claims().ok()?;
        (root.check().is_ok() && root.key_id == claims.root_key_id).then_some(root)
    }

    /// Checks the signature chain (module docs, steps 1–4) at `now_unix_s`.
    ///
    /// A root nobody trusts that came with the signature (a user's key) is
    /// checked as if it were trusted: an intact chain gives
    /// [`VerifyError::UntrustedKey`] (the apps ask the user), a broken one
    /// its integrity error (refused, never asked about).
    pub fn verify_signature(
        &self,
        trust: &TrustStore,
        now_unix_s: i64,
    ) -> Result<Signer, VerifyError> {
        match self.verify_chain(trust, now_unix_s) {
            Err(VerifyError::UnknownRoot(id)) => match self.embedded_root() {
                Some(root) if root.key_id == id => {
                    let own = TrustStore {
                        roots: vec![root.clone()],
                        revoked: trust.revoked.clone(),
                    };
                    self.verify_chain(&own, now_unix_s)?;
                    Err(VerifyError::UntrustedKey(id))
                }
                _ => Err(VerifyError::UnknownRoot(id)),
            },
            r => r,
        }
    }

    fn verify_chain(&self, trust: &TrustStore, now_unix_s: i64) -> Result<Signer, VerifyError> {
        let sig = self.signature.as_ref().ok_or(VerifyError::Unsigned)?;
        let (claims, root) = sig.key.verify(trust)?;
        for id in [root.key_id, claims.key_id] {
            if trust.revoked.contains(&id) {
                return Err(VerifyError::Revoked(id));
            }
        }
        verify(
            &claims.public_key,
            MANIFEST_CONTEXT,
            self.raw.get(),
            &sig.signature,
        )
        .map_err(|_| VerifyError::BadSignature("manifest"))?;
        let created = self.manifest.created_unix_s;
        if created < claims.valid_from_unix_s || created > claims.valid_until_unix_s {
            return Err(VerifyError::KeyNotValid {
                key: claims.key_id,
                created_unix_s: created,
                from_unix_s: claims.valid_from_unix_s,
                until_unix_s: claims.valid_until_unix_s,
            });
        }
        if created > now_unix_s.saturating_add(MAX_CLOCK_SKEW_S) {
            return Err(VerifyError::FromTheFuture {
                created_unix_s: created,
                now_unix_s,
            });
        }
        Ok(Signer {
            root_name: root.name.clone(),
            root_key_id: root.key_id,
            root_dev_only: root.dev_only,
            root_user: root.user,
            signing_key: claims,
        })
    }
}

/// What to do with packages that are intact but not signed by a trusted
/// key (spec §4.7, §12). Integrity failures are always refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnsignedPolicy {
    /// Refuse them (downloads, the cache, `--require-signed`).
    Refuse,
    /// Load them with a warning (local builds, `--allow-unsigned`).
    Warn,
}

/// Outcome of the trust check under a policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrustStatus {
    /// Signed by a trusted root.
    Trusted(Signer),
    /// Accepted by policy despite the reason (unsigned, unknown root, ...).
    Untrusted(String),
}

impl TrustStatus {
    pub fn is_trusted(&self) -> bool {
        matches!(self, Self::Trusted(_))
    }
}

impl fmt::Display for TrustStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Trusted(s) if s.root_user => write!(
                f,
                "UNOFFICIAL: signed by {:?} (a user key you trust; the name is not verified), key {}",
                s.root_name, s.root_key_id
            ),
            Self::Trusted(s) => write!(
                f,
                "signed by {} ({}), root {}{} ({})",
                s.signing_key.name,
                s.signing_key.key_id,
                s.root_name,
                if s.root_dev_only {
                    " [development]"
                } else {
                    ""
                },
                s.root_key_id
            ),
            Self::Untrusted(why) => write!(f, "NOT TRUSTED: {why}"),
        }
    }
}

/// Applies `policy` to a signature check.
pub fn apply_policy(
    result: Result<Signer, VerifyError>,
    policy: UnsignedPolicy,
) -> Result<TrustStatus, VerifyError> {
    match result {
        Ok(s) => Ok(TrustStatus::Trusted(s)),
        Err(e) if e.is_trust_failure() && !e.needs_consent() && policy == UnsignedPolicy::Warn => {
            Ok(TrustStatus::Untrusted(e.to_string()))
        }
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::package::{RoadStrip, Tile, TileKey, WorldPackage};

    const DAY: i64 = 86_400;
    const T0: i64 = 1_800_000_000;

    fn package_bytes(graph: bool) -> Vec<u8> {
        let mut tiles = std::collections::BTreeMap::new();
        for (x, z) in [(0, 0), (-1, 3)] {
            let key = TileKey { x, z };
            tiles.insert(
                key,
                Tile {
                    key,
                    heights: vec![1.0; 9],
                    roads: vec![RoadStrip {
                        class: crate::graph::RoadClass::Residential,
                        width_m: 4.0,
                        points: vec![[0.0; 3], [1.0, 2.0, 3.0]],
                        surface: crate::RoadSurface::Asphalt,
                        dress: crate::RoadDress::of_class(
                            crate::graph::RoadClass::Residential,
                            4.0,
                        ),
                        lit: crate::RoadLit::Unknown,
                        condition: Default::default(),
                    }],
                },
            );
        }
        WorldPackage {
            name: "Test".into(),
            origin: (47.0, 9.5),
            tile_size_m: 1000.0,
            samples: 3,
            tiles,
            graph: graph
                .then(crate::graph::RoadGraph::default)
                .map(std::sync::Arc::new),
            routes: Vec::new(),
            region: None,
            time_zone: None,
            landuse: None,
            buildings: None,
            bridges: None,
            look: Default::default(),
            obstacles: None,
            places: None,
            junctions: None,
            traffic: None,
            aero: None,
            projection: None,
        }
        .to_bytes()
    }

    fn keys() -> (RootKeyPair, SigningKeyPair) {
        let root = RootKeyPair::from_seed("Test root", [7; 32]);
        let seed = [9; 32];
        let cert = root.certify(
            "test signing",
            SigningKeyPair::public_key_of(seed),
            T0 - DAY,
            T0 + 30 * DAY,
        );
        (root, SigningKeyPair::new(seed, cert).unwrap())
    }

    #[test]
    fn signed_documents_check_the_chain_context_and_time() {
        const CTX: &[u8] = b"OCW test document v1\0";
        let (root, key) = keys();
        let trust = TrustStore::new([root.public()]);
        let doc = key.sign_document(CTX, &serde_json::json!({"hearts": 12}));
        let json = serde_json::to_string(&doc).unwrap();
        let doc: SignedDocument = serde_json::from_str(&json).unwrap();
        assert!(doc.verify(&trust, CTX, T0, T0).is_ok());
        assert!(doc.signed_json().contains("12"));
        // Another context, another root, a revoked key, outside validity.
        assert!(matches!(
            doc.verify(&trust, b"other\0", T0, T0),
            Err(VerifyError::BadSignature(_))
        ));
        let other = TrustStore::new([RootKeyPair::from_seed("Other", [5; 32]).public()]);
        assert!(matches!(
            doc.verify(&other, CTX, T0, T0),
            Err(VerifyError::UnknownRoot(_))
        ));
        let mut revoked = trust.clone();
        revoked.revoked.push(key.claims().key_id);
        assert!(matches!(
            doc.verify(&revoked, CTX, T0, T0),
            Err(VerifyError::Revoked(_))
        ));
        assert!(matches!(
            doc.verify(&trust, CTX, T0 + 60 * DAY, T0 + 60 * DAY),
            Err(VerifyError::KeyNotValid { .. })
        ));
        assert!(matches!(
            doc.verify(&trust, CTX, T0 + 3 * DAY, T0),
            Err(VerifyError::FromTheFuture { .. })
        ));
        // A changed document fails.
        let tampered = json.replace("\"hearts\": 12", "\"hearts\": 99");
        assert_ne!(tampered, json);
        let tampered: SignedDocument = serde_json::from_str(&tampered).unwrap();
        assert!(tampered.verify(&trust, CTX, T0, T0).is_err());
    }

    fn manifest(bytes: &[u8]) -> Manifest {
        let mut m = Manifest::new(
            "test/region",
            "Test Region",
            3,
            T0,
            "test 1.0",
            vec![Attribution::openstreetmap(), Attribution::srtm()],
        )
        .unwrap();
        m.add_file("region.ocwpkg", bytes).unwrap();
        m
    }

    /// 16H Q9: the patch a package was built with, recorded by name and
    /// SHA-256; signed and unsigned manifests keep it.
    #[test]
    fn patch_record_round_trips() {
        let bytes = package_bytes(true);
        let mut m = manifest(&bytes);
        let patch = b"ocwpatch = 1\npackage = \"test/region\"\n";
        m.patches
            .push(PatchFile::of("region.ocwpatch", patch).unwrap());
        let (_, key) = keys();
        for signed in [
            SignedManifest::unsigned(&m),
            SignedManifest::signed(&m, &key),
        ] {
            let json = signed.to_json();
            assert!(json.contains("region.ocwpatch"), "{json}");
            let back = SignedManifest::parse(&json).unwrap();
            assert_eq!(back.manifest, m);
            assert_eq!(back.manifest.patches[0].size, patch.len() as u64);
            assert_eq!(back.manifest.patches[0].sha256, sha256(patch));
        }
        let (root, _) = keys();
        let trust = TrustStore::new([root.public()]);
        let back = SignedManifest::parse(&SignedManifest::signed(&m, &key).to_json()).unwrap();
        assert!(back.verify_signature(&trust, T0).is_ok());
        // A bad file name is refused, as in `files`.
        assert!(PatchFile::of("../x.ocwpatch", patch).is_err());
        assert!(PatchFile::of(".hidden", patch).is_err());
    }

    /// Manifests written before 16H Q9 have no `patches`: they read as
    /// none, and a manifest without patches writes no field (byte-identical
    /// to before).
    #[test]
    fn manifests_without_a_patch_record() {
        let m = manifest(&package_bytes(true));
        let json = SignedManifest::unsigned(&m).to_json();
        assert!(!json.contains("patches"), "{json}");
        let back = SignedManifest::parse(&json).unwrap();
        assert!(back.manifest.patches.is_empty());
        // An old reader (the fields before 16H Q9) reads a new manifest:
        // the unknown field is skipped.
        #[derive(Deserialize)]
        #[allow(dead_code)]
        struct OldManifest {
            format: u32,
            id: String,
            name: String,
            version: u64,
            created_unix_s: i64,
            generator: String,
            package_format: String,
            attribution: Vec<Attribution>,
            files: Vec<FileEntry>,
            #[serde(default)]
            bounds: Option<Bounds>,
        }
        let mut with = m.clone();
        with.patches
            .push(PatchFile::of("region.ocwpatch", b"x").unwrap());
        let text = serde_json::to_string(&with).unwrap();
        assert!(text.contains("\"patches\""));
        let old: OldManifest = serde_json::from_str(&text).unwrap();
        assert_eq!(old.id, "test/region");
        assert_eq!(old.files, with.files);
    }

    /// The build recipe's record (16H Q17 (a)): absent writes nothing;
    /// present, it reads back (signed: the signature holds) and an older
    /// reader skips it.
    #[test]
    fn the_recipe_record() {
        let m = manifest(&package_bytes(true));
        let json = SignedManifest::unsigned(&m).to_json();
        assert!(!json.contains("recipe"), "{json}");
        assert_eq!(SignedManifest::parse(&json).unwrap().manifest.recipe, None);
        let mut with = m.clone();
        with.recipe = Some(PatchFile::of("region.recipe.toml", b"ocwrecipe = 1").unwrap());
        let (root, key) = keys();
        let signed = SignedManifest::signed(&with, &key).to_json();
        assert!(signed.contains("region.recipe.toml"));
        let back = SignedManifest::parse(&signed).unwrap();
        assert_eq!(back.manifest, with);
        let trust = TrustStore::new([root.public()]);
        assert!(back.verify_signature(&trust, T0).is_ok());
        let r = back.manifest.recipe.unwrap();
        assert_eq!(r.status(Some(b"ocwrecipe = 1")), PatchStatus::Same);
        assert!(matches!(
            r.status(Some(b"other")),
            PatchStatus::Changed { .. }
        ));
        #[derive(Deserialize)]
        #[allow(dead_code)]
        struct Old {
            id: String,
            files: Vec<FileEntry>,
        }
        let old: Old = serde_json::from_str(&serde_json::to_string(&with).unwrap()).unwrap();
        assert_eq!(old.id, with.id);
    }

    /// The patch next to a package: the same, missing or changed.
    #[test]
    fn patch_status_next_to_the_package() {
        let p = PatchFile::of("a.ocwpatch", b"one").unwrap();
        assert_eq!(p.status(Some(b"one")), PatchStatus::Same);
        assert_eq!(p.status(None), PatchStatus::Missing);
        let changed = p.status(Some(b"two"));
        assert_eq!(
            changed,
            PatchStatus::Changed {
                size: 3,
                sha256: sha256(b"two")
            }
        );
        assert!(p.describe(&changed).contains("CHANGED"));
        assert!(p.describe(&PatchStatus::Missing).contains("MISSING"));
        assert!(p.describe(&PatchStatus::Same).contains("OK"));
    }

    #[test]
    fn land_use_and_buildings_sections_are_chunks() {
        let mut p = WorldPackage::from_bytes(&package_bytes(true)).unwrap();
        p.landuse = Some(crate::landuse::LandUse {
            cells: 2,
            tiles: [(
                crate::package::TileKey { x: 0, z: 0 },
                crate::landuse::LandUseTile {
                    classes: vec![crate::landuse::LandClass::Forest; 4],
                    water: vec![],
                },
            )]
            .into_iter()
            .collect(),
        });
        p.buildings = Some(Default::default());
        let bytes = p.to_bytes();
        let chunks = package_chunks(&bytes).unwrap();
        let names: Vec<&str> = chunks.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(
            names[3..],
            ["sections", "section GRPH", "section LUSE", "section BLDG"]
        );
        let m = manifest(&bytes);
        for (name, r) in &chunks {
            m.verify_chunk("region.ocwpkg", name, &bytes[r.clone()])
                .unwrap();
        }
    }

    #[test]
    fn chunks_cover_the_package_and_verify_alone() {
        for graph in [false, true] {
            let bytes = package_bytes(graph);
            let chunks = package_chunks(&bytes).unwrap();
            let names: Vec<&str> = chunks.iter().map(|(n, _)| n.as_str()).collect();
            if graph {
                assert_eq!(
                    names,
                    [
                        "header",
                        "tile -1,3",
                        "tile 0,0",
                        "sections",
                        "section GRPH"
                    ]
                );
            } else {
                assert_eq!(names, ["header", "tile -1,3", "tile 0,0"]);
            }
            // Contiguous and complete.
            let mut at = 0;
            for (_, r) in &chunks {
                assert_eq!(r.start, at);
                at = r.end;
            }
            assert_eq!(at, bytes.len());
            let m = manifest(&bytes);
            assert_eq!(
                m.package_format,
                if graph { "OCWPKG02" } else { "OCWPKG01" }
            );
            for (name, r) in &chunks {
                m.verify_chunk("region.ocwpkg", name, &bytes[r.clone()])
                    .unwrap();
            }
            let (name, r) = &chunks[1];
            let mut tile = bytes[r.clone()].to_vec();
            tile[9] ^= 1;
            assert!(m.verify_chunk("region.ocwpkg", name, &tile).is_err());
        }
        assert!(package_chunks(b"OCWPKG02\x05\0\0\0ab").is_err());
        let mut long = package_bytes(true);
        long.push(0);
        assert!(package_chunks(&long).is_err());
    }

    #[test]
    fn the_region_box_goes_into_the_manifest() {
        let (root, signing) = keys();
        // Without a region section: no bounds, and the field is left out
        // (older readers and signatures see the same JSON as before).
        let m = manifest(&package_bytes(true));
        assert_eq!(m.bounds, None);
        assert!(!SignedManifest::unsigned(&m).to_json().contains("bounds"));
        let mut p = WorldPackage::from_bytes(&package_bytes(true)).unwrap();
        p.region = Some(crate::region::PackageRegion::bbox(47.0, 9.4, 47.1, 9.6));
        let bytes = p.to_bytes();
        let m = manifest(&bytes);
        assert_eq!(
            m.bounds,
            Some(Bounds {
                south: 47.0,
                west: 9.4,
                north: 47.1,
                east: 9.6
            })
        );
        let json = SignedManifest::signed(&m, &signing).to_json();
        let parsed = SignedManifest::parse(&json).unwrap();
        assert_eq!(parsed.manifest.bounds, m.bounds);
        parsed
            .verify_signature(&TrustStore::new([root.public()]), T0)
            .unwrap();
        assert!(m.bounds.unwrap().region().contains((47.05, 9.5)));
    }

    #[test]
    fn signed_manifest_round_trip_and_verify() {
        let (root, signing) = keys();
        let bytes = package_bytes(true);
        let m = manifest(&bytes);
        let file = SignedManifest::signed(&m, &signing).to_json();
        let parsed = SignedManifest::parse(&file).unwrap();
        assert_eq!(parsed.manifest, m);
        let trust = TrustStore::new([root.public()]);
        let signer = parsed.verify_signature(&trust, T0 + 100 * DAY).unwrap();
        assert_eq!(signer.root_name, "Test root");
        assert_eq!(signer.signing_key.name, "test signing");
        parsed
            .manifest
            .verify_file("region.ocwpkg", &bytes)
            .unwrap();
        // Identity for the protocol (client and server ride the same world).
        let id = m.identity().unwrap();
        assert_eq!((id.id.as_str(), id.version), ("test/region", 3));
        assert_eq!(id.content_hash, sha256(&bytes));
        assert_eq!(m.content_hash(), Some(sha256(&bytes)));
        assert_eq!(m.package_id(), "test/region");
        // Attribution survives, incl. the ODbL notice.
        assert!(
            parsed.manifest.attribution[0]
                .notice
                .contains("© OpenStreetMap contributors")
        );
    }

    #[test]
    fn tampering_is_detected() {
        let (root, signing) = keys();
        let trust = TrustStore::new([root.public()]);
        let bytes = package_bytes(true);
        let file = SignedManifest::signed(&manifest(&bytes), &signing).to_json();
        // A changed manifest field (here the version) breaks the signature.
        let edited = file.replacen("\"version\": 3", "\"version\": 4", 1);
        assert_ne!(edited, file);
        assert_eq!(
            SignedManifest::parse(&edited)
                .unwrap()
                .verify_signature(&trust, T0),
            Err(VerifyError::BadSignature("manifest"))
        );
        // A changed validity period breaks the certificate.
        let until = (T0 + 30 * DAY).to_string();
        let edited = file.replacen(&until, &(T0 + 3000 * DAY).to_string(), 1);
        assert_eq!(
            SignedManifest::parse(&edited)
                .unwrap()
                .verify_signature(&trust, T0),
            Err(VerifyError::BadSignature("signing key certificate"))
        );
        // A changed package byte or length.
        let m = SignedManifest::parse(&file).unwrap().manifest;
        let mut b = bytes.clone();
        b[20] ^= 0x40;
        let e = m.verify_file("region.ocwpkg", &b).unwrap_err();
        assert!(matches!(e, VerifyError::HashMismatch(_)) && e.is_integrity_failure());
        assert!(matches!(
            m.verify_file("region.ocwpkg", &bytes[1..]),
            Err(VerifyError::SizeMismatch { .. })
        ));
        assert!(matches!(
            m.verify_file("other.ocwpkg", &bytes),
            Err(VerifyError::MissingFile(_))
        ));
        // A self-made key chain (attacker's root) is not trusted.
        let evil = RootKeyPair::from_seed("Evil", [1; 32]);
        let cert = evil.certify("evil", SigningKeyPair::public_key_of([2; 32]), 0, i64::MAX);
        let evil_signed = SignedManifest::signed(
            &manifest(&bytes),
            &SigningKeyPair::new([2; 32], cert).unwrap(),
        );
        let e = evil_signed.verify_signature(&trust, T0).unwrap_err();
        assert_eq!(e, VerifyError::UnknownRoot(evil.public().key_id));
        assert!(e.is_trust_failure());
        // A certificate swapped from another root, re-pointed at ours.
        let swapped = evil_signed.to_json().replace(
            &evil.public().key_id.to_string(),
            &root.public().key_id.to_string(),
        );
        assert_eq!(
            SignedManifest::parse(&swapped)
                .unwrap()
                .verify_signature(&trust, T0),
            Err(VerifyError::BadSignature("signing key certificate"))
        );
    }

    #[test]
    fn validity_revocation_and_policy() {
        let (root, signing) = keys();
        let bytes = package_bytes(false);
        let mut trust = TrustStore::new([root.public()]);
        let mut m = manifest(&bytes);
        // Created after the signing key expired.
        m.created_unix_s = T0 + 31 * DAY;
        let late = SignedManifest::signed(&m, &signing);
        let e = late.verify_signature(&trust, T0 + 31 * DAY).unwrap_err();
        assert!(matches!(e, VerifyError::KeyNotValid { .. }) && e.is_trust_failure());
        // Created within the period: still fine long after expiry (offline cache).
        m.created_unix_s = T0;
        let ok = SignedManifest::signed(&m, &signing);
        assert!(ok.verify_signature(&trust, T0 + 1000 * DAY).is_ok());
        // But not if the clock says it is from the future.
        assert!(matches!(
            ok.verify_signature(&trust, T0 - 2 * DAY),
            Err(VerifyError::FromTheFuture { .. })
        ));
        // Revoked signing key or root.
        trust.revoked.push(signing.claims().key_id);
        let e = ok.verify_signature(&trust, T0).unwrap_err();
        assert!(matches!(e, VerifyError::Revoked(_)) && e.is_integrity_failure());
        trust.revoked = vec![root.public().key_id];
        assert!(matches!(
            ok.verify_signature(&trust, T0),
            Err(VerifyError::Revoked(_))
        ));
        trust.revoked.clear();
        // Unsigned: refused or warned about by policy.
        let unsigned = SignedManifest::parse(&SignedManifest::unsigned(&m).to_json()).unwrap();
        assert!(!unsigned.is_signed());
        let r = unsigned.verify_signature(&trust, T0);
        assert_eq!(r, Err(VerifyError::Unsigned));
        assert_eq!(
            apply_policy(r.clone(), UnsignedPolicy::Refuse),
            Err(VerifyError::Unsigned)
        );
        let warned = apply_policy(r, UnsignedPolicy::Warn).unwrap();
        assert!(!warned.is_trusted() && warned.to_string().contains("not signed"));
        // Integrity failures are refused even under Warn.
        assert!(
            apply_policy(
                Err(VerifyError::BadSignature("manifest")),
                UnsignedPolicy::Warn
            )
            .is_err()
        );
        let trusted = apply_policy(ok.verify_signature(&trust, T0), UnsignedPolicy::Refuse);
        assert!(trusted.unwrap().is_trusted());
    }

    #[test]
    fn key_files_round_trip() {
        let (root, signing) = keys();
        let r = RootKeyPair::from_json(&root.to_json()).unwrap();
        assert_eq!(r.public(), root.public());
        assert_eq!(
            RootKey::parse(&root.public().to_json()).unwrap(),
            root.public()
        );
        let s = SigningKeyPair::from_json(&signing.to_json()).unwrap();
        assert_eq!(s.claims(), signing.claims());
        assert_eq!(s.claims().root_key_id, root.public().key_id);
        // Mismatched or wrong-kind files are rejected.
        assert!(RootKeyPair::from_json(&signing.to_json()).is_err());
        assert!(RootKey::parse(&root.to_json()).is_err());
        let bad_id = root
            .public()
            .to_json()
            .replace(&root.public().key_id.to_string(), "0011223344556677");
        assert!(RootKey::parse(&bad_id).is_err());
        assert!(SigningKeyPair::new([3; 32], signing.cert.clone()).is_err());
    }

    #[test]
    fn ids_and_hex() {
        for ok in ["europe/liechtenstein", "test", "a-b_c/0/x"] {
            validate_id(ok).unwrap();
        }
        for bad in ["", "Europe", "a//b", "../x", "a/.b", "a b", "a\\b", "/a"] {
            assert!(validate_id(bad).is_err(), "{bad}");
        }
        assert!(Manifest::new("../evil", "", 1, 0, "", vec![]).is_err());
        let mut m = manifest(&package_bytes(false));
        assert!(m.add_file("../x", b"").is_err());
        assert!(m.add_file(".hidden", b"").is_err());
        // A manifest with a bad file name or newer format is rejected on parse.
        m.files[0].path = "a/b".into();
        assert!(SignedManifest::parse(&SignedManifest::unsigned(&m).to_json()).is_err());
        let mut m = manifest(&package_bytes(false));
        m.format = 2;
        let e = SignedManifest::parse(&SignedManifest::unsigned(&m).to_json()).unwrap_err();
        assert!(e.to_string().contains("please update"));
        let h: Hex<4> = Hex::parse("00ff10Ab").unwrap();
        assert_eq!(h.0, [0, 255, 16, 171]);
        assert_eq!(h.to_string(), "00ff10ab");
        assert!(Hex::<4>::parse("00ff10").is_err());
        assert!(Hex::<2>::parse("zzzz").is_err());
        assert!(Hex::<2>::parse("éé").is_err());
        let local = PackageIdentity::local("Vaduz – Malbun", b"x");
        assert_eq!(local.id, "local/vaduz---malbun");
        validate_id(&local.id).unwrap();
        assert_eq!(PackageIdentity::local("", b"x").id, "local/world");
    }

    /// A user's own key (spec §4.7 *user keys*): a root of their own with
    /// a signing key that embeds it. Fictional test names only.
    fn user_keys(seed: u8) -> (RootKeyPair, SigningKeyPair) {
        let root = RootKeyPair::from_seed("Ada Rider", [seed; 32]);
        let s = [seed.wrapping_add(1); 32];
        let cert = root.certify(
            "Ada Rider",
            SigningKeyPair::public_key_of(s),
            T0 - DAY,
            T0 + 3650 * DAY,
        );
        let key = SigningKeyPair::new(s, cert)
            .unwrap()
            .with_root(root.public())
            .unwrap();
        (root, key)
    }

    #[test]
    fn fingerprints_are_stable_grouped_and_match_typed_forms() {
        let pk = RootKeyPair::from_seed("x", [3; 32]).public();
        let f = pk.fingerprint();
        // SHA-256 of the raw 32 bytes, 16 groups of four upper-case digits.
        assert_eq!(f.0, sha256(&pk.public_key.0).0);
        let groups = f.groups();
        assert_eq!(groups.len(), FINGERPRINT_GROUPS);
        assert!(groups.iter().all(|g| {
            g.len() == 4
                && g.chars()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_lowercase())
        }));
        let shown = f.to_string();
        assert_eq!(shown.len(), 16 * 4 + 15);
        assert_eq!(f.lines(8).len(), 2);
        assert_eq!(f.lines(8).join(" "), shown);
        assert!(f.short().starts_with(&f.lines(8)[0]));
        // The key id is its first four groups.
        assert_eq!(f.key_id(), pk.key_id);
        assert_eq!(f.hex()[..16], pk.key_id.to_string());
        // Stable: the same key, the same fingerprint, a pinned value.
        assert_eq!(Fingerprint::of(&pk.public_key.0), f);
        assert_eq!(
            Fingerprint::of(&[0; 32]).to_string(),
            "66687AAD F862BD77 6C8FC18B 8E9F8E20 08971485 6EE233B3 902A591D 0D5F2925"
                .replace(' ', "")
                .as_bytes()
                .chunks(4)
                .map(|c| std::str::from_utf8(c).unwrap())
                .collect::<Vec<_>>()
                .join(" ")
        );
        // Typed forms: any case, spaces, colons, a prefix of 8+ digits.
        assert!(f.matches(&shown));
        assert!(f.matches(&shown.to_lowercase().replace(' ', ":")));
        assert!(f.matches(&groups[..2].join(" ")));
        assert!(f.matches(&f.short()));
        assert!(!f.matches(&groups[0]), "too short");
        assert!(!f.matches("zzzz zzzz"));
        assert!(!Fingerprint::of(&[1; 32]).matches(&shown));
    }

    #[test]
    fn a_user_key_is_checked_with_its_own_root_and_needs_consent() {
        let (root, key) = user_keys(40);
        let m = manifest(&package_bytes(true));
        let signed = SignedManifest::signed(&m, &key);
        // The root travels with the signature (and round-trips).
        let text = signed.to_json();
        assert!(text.contains("\"root\""));
        let parsed = SignedManifest::parse(&text).unwrap();
        assert_eq!(parsed.embedded_root(), Some(&root.public()));
        // Nobody trusts it: intact, so the user is asked – never loaded
        // silently, not even under the warn policy.
        let none = TrustStore::default();
        let err = parsed.verify_signature(&none, T0).unwrap_err();
        assert_eq!(err, VerifyError::UntrustedKey(root.public().key_id));
        assert!(err.is_trust_failure() && err.needs_consent());
        assert!(apply_policy(Err(err.clone()), UnsignedPolicy::Warn).is_err());
        // Trusted as a user key: accepted, marked unofficial.
        let mut user = root.public();
        user.user = true;
        let s = parsed
            .verify_signature(&TrustStore::new([user]), T0)
            .unwrap();
        assert!(s.root_user);
        assert_eq!(s.root_name, "Ada Rider");
        assert!(TrustStatus::Trusted(s).to_string().contains("UNOFFICIAL"));
        // The signing key file keeps the root.
        let again = SigningKeyPair::from_json(&key.to_json()).unwrap();
        assert_eq!(again.root, Some(root.public()));
        // Official keys embed nothing: their manifests stay as before.
        let (_, official) = keys();
        assert!(
            !SignedManifest::signed(&m, &official)
                .to_json()
                .contains("\"root\"")
        );
        // A root that did not certify the key is not accepted.
        let other = RootKeyPair::from_seed("Mallory", [50; 32]).public();
        let (_, plain) = keys();
        assert!(plain.with_root(other).is_err());
    }

    #[test]
    fn a_broken_user_signature_is_refused_never_asked_about() {
        let (_, key) = user_keys(60);
        let m = manifest(&package_bytes(true));
        let text = SignedManifest::signed(&m, &key).to_json();
        // Change the signed part: the signature no longer matches.
        let tampered = text.replacen("Test Region", "Test Regiom", 1);
        let err = SignedManifest::parse(&tampered)
            .unwrap()
            .verify_signature(&TrustStore::default(), T0)
            .unwrap_err();
        assert_eq!(err, VerifyError::BadSignature("manifest"));
        assert!(err.is_integrity_failure() && !err.needs_consent());
        // Another root swapped in: not the certifying root, so it is
        // ignored and the root stays unknown (refused as before).
        let (other, _) = user_keys(70);
        let mut v: serde_json::Value = serde_json::from_str(&text).unwrap();
        v["signature"]["root"] = serde_json::from_str(&other.public().to_json()).unwrap();
        let swapped = SignedManifest::parse(&v.to_string()).unwrap();
        assert!(swapped.embedded_root().is_none());
        assert!(matches!(
            swapped.verify_signature(&TrustStore::default(), T0),
            Err(VerifyError::UnknownRoot(_))
        ));
    }
}
