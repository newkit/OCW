//! The game server follows the newest world version (spec 4.7.4 *The
//! game server follows the newest world version*, stage 1): a server
//! started on a grid's `latest` (`--world …/grid/latest[#ZONE]`) reads
//! the version `latest` names and that version's signed root whenever a
//! room opens, and opens the room on it; every room keeps the version it
//! opened on. A version whose root fails the signature check is ignored
//! (logged once) and the last good version is used. A version whose
//! root lacks the asked zone (a far-view-only version of a piece-by-piece
//! build, spec 10.68) counts as broken too: at the start the last good
//! version (remembered in a state file) or else the newest version of the
//! same world (`world_key`) that has the zone is chosen, never another
//! world's; a later one without the zone is ignored.
//!
//! The earth root is followed the same way (spec 4.7.5 *E4d – built*): a
//! server started on an earth folder (`…/earth`, `…/earth/latest` or
//! `…/earth/root.json`, each with an optional `#LAT,LON`) reads the
//! version `earth/latest` names from `versions/<version>.json`, checks its
//! signature, and each room opens on it and pins it (version and root
//! SHA-256) for its session; a newer version published meanwhile is taken
//! by the rooms opened after it.
//!
//! Reads the server's own files (the files site's grid folder on the
//! server's disk); native only.

use std::path::{Path, PathBuf};

use ocw_world::grid::earth;
use ocw_world::grid::root;
use ocw_world::manifest::{Sha256Hash, TrustStore, UnsignedPolicy};
use ocw_worldstore::stream::grid::{
    IndexKind, source_of, split_suffix, start_suffix, version_spec,
};

/// A version of the followed grid whose root was read and checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownVersion {
    /// The version's name (its folder beside `latest`).
    pub version: String,
    /// Its root manifest's SHA-256 (the version's identity).
    pub root_sha256: Sha256Hash,
}

/// The version a room opens on: the spec the loader opens
/// (`…/grid/<version>/root.json[#ZONE]`) and the version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub spec: String,
    pub known: KnownVersion,
}

/// A grid's `latest` on this computer, followed (see the module docs).
#[derive(Debug, Clone)]
pub struct LatestGrid {
    /// The `latest` file.
    latest: PathBuf,
    /// The spec as given (`…/grid/latest[#ZONE]`).
    spec: String,
    /// The newest version that passed the check.
    good: Option<KnownVersion>,
    /// The last version refused (its name and root, logged once).
    refused: Option<(String, Sha256Hash)>,
    /// Every version given out (rooms opened on it).
    seen: Vec<KnownVersion>,
    /// The folder of the file that remembers the last good version
    /// ([`Self::with_state_dir`]); none: nothing is remembered.
    state_dir: Option<PathBuf>,
    /// An earth folder's `latest` (spec 4.7.5 *E4d – built*): its versions
    /// are `versions/<version>.json`, signed earth roots.
    earth: bool,
}

/// The `latest` of the earth folder `path` names (the folder, its `latest`
/// or its `root.json`, an earth root by content); `None` for anything
/// else.
pub fn earth_latest_of(path: &str) -> Option<PathBuf> {
    if path.contains("://") {
        return None;
    }
    let p = Path::new(path);
    let dir = if p.is_dir() {
        p.to_path_buf()
    } else {
        let name = p.file_name()?.to_str()?;
        if name != earth::EARTH_LATEST_FILE && name != earth::EARTH_ROOT_FILE {
            return None;
        }
        p.parent()?.to_path_buf()
    };
    let latest = dir.join(earth::EARTH_LATEST_FILE);
    let root = std::fs::read(dir.join(earth::EARTH_ROOT_FILE)).ok()?;
    (latest.is_file()
        && dir.join(earth::VERSIONS_DIR).is_dir()
        && ocw_worldstore::stream::grid::earth::is_earth_root(&root))
    .then_some(latest)
}

/// Whether `spec` names an earth root on this computer (an earth folder,
/// its `latest`, `root.json` or a `versions/<version>.json`), with an
/// optional `#LAT,LON`.
pub fn is_earth_spec(spec: &str) -> bool {
    let (path, zone, _) = split_suffix(spec);
    zone.is_none()
        && (earth_latest_of(path).is_some()
            || source_of(path).is_some_and(|s| s.kind == IndexKind::EarthVersion))
}

/// `spec` (an earth spec, [`is_earth_spec`]) starting at `(lat, lon)`: its
/// `#LAT,LON` replaced (each room of one earth at its own place).
pub fn earth_spec_at(spec: &str, lat: f64, lon: f64) -> String {
    let (path, _, _) = split_suffix(spec);
    format!("{path}{}", start_suffix(lat, lon))
}

impl LatestGrid {
    /// `spec` names a grid's `latest` file on this computer
    /// (`…/grid/latest`, with an optional `#ZONE`); `None` for anything
    /// else (a fixed version's root, a package, a URL).
    pub fn of(spec: &str) -> Option<Self> {
        let (path, zone, _) = split_suffix(spec);
        if zone.is_none()
            && let Some(latest) = earth_latest_of(path)
        {
            return Some(Self {
                latest,
                spec: spec.to_owned(),
                good: None,
                refused: None,
                seen: Vec::new(),
                state_dir: None,
                earth: true,
            });
        }
        let src = source_of(spec)?;
        if src.kind != IndexKind::Latest || src.dir.contains("://") {
            return None;
        }
        let latest = PathBuf::from(src.url());
        latest.is_file().then(|| Self {
            latest,
            spec: spec.to_owned(),
            good: None,
            refused: None,
            seen: Vec::new(),
            state_dir: None,
            earth: false,
        })
    }

    /// Whether this follows an earth folder's `latest`.
    pub fn is_earth(&self) -> bool {
        self.earth
    }

    /// Remembers the last good version in `dir` (one small file per
    /// followed `latest`): when `latest` names an unusable version at the
    /// next start, that version is preferred over any guess.
    pub fn with_state_dir(mut self, dir: PathBuf) -> Self {
        self.state_dir = Some(dir);
        self
    }

    /// The default folder of the remembered versions:
    /// `<data dir>/ocw/server/`.
    pub fn default_state_dir() -> PathBuf {
        dirs::data_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("ocw/server")
    }

    /// The file that remembers this `latest`'s last good version.
    fn state_file(&self) -> Option<PathBuf> {
        let dir = self.state_dir.as_ref()?;
        let canon = self.latest.canonicalize().unwrap_or(self.latest.clone());
        let id = ocw_world::manifest::sha256(canon.to_string_lossy().as_bytes()).to_string();
        Some(dir.join(format!("latest-{}.txt", &id[..16])))
    }

    fn remembered(&self) -> Option<String> {
        let text = std::fs::read_to_string(self.state_file()?).ok()?;
        let v = text.lines().next()?.trim();
        (!v.is_empty()).then(|| v.to_owned())
    }

    fn remember(&self, version: &str) {
        let Some(f) = self.state_file() else { return };
        if self.remembered().as_deref() == Some(version) {
            return;
        }
        let r = f
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&f, format!("{version}\n")));
        if let Err(e) = r {
            tracing::warn!(file = %f.display(), error = %e, "the last good world version could not be remembered");
        }
    }

    /// Whether `spec` names this grid's `latest` (any zone).
    pub fn follows(&self, spec: &str) -> bool {
        Self::of(spec).is_some_and(|o| same_file(&o.latest, &self.latest))
    }

    /// The newest version known to be good (none before the first
    /// [`Self::resolve`] that passed).
    pub fn newest(&self) -> Option<&KnownVersion> {
        self.good.as_ref()
    }

    /// Whether a world riding `version` with the root `root_sha256` (hex)
    /// was opened on a version this follower gave out.
    pub fn opened(&self, version: &str, root_sha256: &str) -> bool {
        self.seen
            .iter()
            .any(|k| k.version == version && k.root_sha256.to_string() == root_sha256)
    }

    /// Reads `latest` and the root of the version it names, checks the
    /// root's signature against `trust` at `now_unix_s` (a trusted key
    /// only: an unsigned or untrusted root is refused too) and gives the
    /// spec of that version with `spec`'s zone (`spec`: this grid's
    /// `latest`, [`Self::follows`]; the spec given at the start when
    /// `None`). A version that fails is ignored and logged, and the last
    /// good version is given; an error only when there is none.
    pub fn resolve(
        &mut self,
        spec: Option<&str>,
        trust: &TrustStore,
        now_unix_s: i64,
    ) -> Result<Resolved, String> {
        let spec = spec.unwrap_or(&self.spec).to_owned();
        let zone = if self.earth { None } else { zone_of(&spec) };
        let first = self.good.is_none();
        let mut read = self.read(trust, now_unix_s, zone);
        if first && let Err((what, e)) = &read {
            match self.fallback(&what.0, trust, now_unix_s, zone) {
                Ok(k) => {
                    tracing::warn!(
                        version = %what.0,
                        error = %e,
                        falls_back_to = %k.version,
                        "the version named by grid/latest is unusable: the last good version, or the newest good version of the same world with the zone, is used"
                    );
                    read = Ok(k);
                }
                Err(why) => {
                    return Err(format!(
                        "{}: the version named by latest ({}) is unusable ({e}) and {why}",
                        self.latest.display(),
                        what.0
                    ));
                }
            }
        }
        match read {
            Ok(known) => {
                self.remember(&known.version);
                if self.good.as_ref() != Some(&known) {
                    tracing::info!(
                        version = %known.version,
                        root = %&known.root_sha256.to_string()[..12],
                        "the newest world version (grid/latest): new rooms open on it"
                    );
                }
                self.good = Some(known);
            }
            Err((what, e)) => {
                if self.refused.as_ref() != Some(&what) {
                    tracing::warn!(
                        version = %what.0,
                        error = %e,
                        keeps = ?self.good.as_ref().map(|g| &g.version),
                        "a world version named by grid/latest is ignored: its root fails the check"
                    );
                    self.refused = Some(what);
                }
            }
        }
        let known = self.good.clone().ok_or_else(|| {
            format!(
                "{}: no version with a root signed by a trusted key{}",
                self.latest.display(),
                zone.map(|z| format!(" and with the zone {z}"))
                    .unwrap_or_default()
            )
        })?;
        let spec = if self.earth {
            self.earth_version_spec(&spec, &known.version)
        } else {
            version_spec(&spec, &known.version)
                .ok_or_else(|| format!("{spec}: not a grid's latest"))?
        };
        if !self.seen.contains(&known) {
            self.seen.push(known.clone());
        }
        Ok(Resolved { spec, known })
    }

    /// The version `latest` names, its root checked; on failure the
    /// version and root refused (for the log) and why.
    fn read(
        &self,
        trust: &TrustStore,
        now_unix_s: i64,
        zone: Option<&str>,
    ) -> Result<KnownVersion, ((String, Sha256Hash), String)> {
        let unread = |v: &str, e: String| ((v.to_owned(), ocw_world::manifest::Hex([0; 32])), e);
        let text = std::fs::read_to_string(&self.latest)
            .map_err(|e| unread("?", format!("{}: {e}", self.latest.display())))?;
        let version = root::read_latest(&text).map_err(|e| unread("?", e))?;
        let dir = self.latest.parent().unwrap_or(Path::new(""));
        if self.earth {
            return self
                .open_earth_version(&version, trust, now_unix_s)
                .map(|(_, k)| k)
                .map_err(|(sha, e)| ((version.clone(), sha), e));
        }
        let path = dir.join(&version).join(root::ROOT_FILE);
        let bytes = std::fs::read(&path)
            .map_err(|e| unread(&version, format!("{}: {e}", path.display())))?;
        let sha = ocw_world::manifest::sha256(&bytes);
        let refused = |e: String| ((version.clone(), sha), e);
        let opened = root::open_root(&bytes, trust, now_unix_s, UnsignedPolicy::Refuse)
            .map_err(|e| refused(format!("{}: {e}", path.display())))?;
        if opened.root.version != version {
            return Err(refused(format!(
                "{}: the root names version {}",
                path.display(),
                opened.root.version
            )));
        }
        if let Some(z) = zone
            && !opened
                .root
                .zones
                .iter()
                .any(|r| r.zone.eq_ignore_ascii_case(z))
        {
            return Err(refused(format!(
                "{}: the grid has no zone {z} (it has {})",
                path.display(),
                opened
                    .root
                    .zones
                    .iter()
                    .map(|r| r.zone.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }
        Ok(KnownVersion {
            version,
            root_sha256: opened.sha256,
        })
    }

    /// What replaces the unusable version `unusable` at the start: the
    /// remembered last good version when it passes the check and has the
    /// zone, else the newest version of the same world
    /// ([`world_key`] of the names) that does. Never another world's.
    fn fallback(
        &self,
        unusable: &str,
        trust: &TrustStore,
        now_unix_s: i64,
        zone: Option<&str>,
    ) -> Result<KnownVersion, String> {
        let dir = self.latest.parent().ok_or("no grid folder")?;
        if self.earth {
            return self.earth_fallback(trust, now_unix_s);
        }
        let check = |version: &str| -> Option<(i64, KnownVersion)> {
            let bytes = std::fs::read(dir.join(version).join(root::ROOT_FILE)).ok()?;
            let o = root::open_root(&bytes, trust, now_unix_s, UnsignedPolicy::Refuse).ok()?;
            let has =
                zone.is_none_or(|z| o.root.zones.iter().any(|r| r.zone.eq_ignore_ascii_case(z)));
            (o.root.version == version && has).then(|| {
                (
                    o.root.created_unix_s,
                    KnownVersion {
                        version: version.to_owned(),
                        root_sha256: o.sha256,
                    },
                )
            })
        };
        if let Some(r) = self.remembered()
            && let Some((_, k)) = check(&r)
        {
            return Ok(k);
        }
        let zone_text = zone
            .map(|z| format!(" with the zone {z}"))
            .unwrap_or_default();
        if unusable == "?" {
            return Err(format!(
                "no remembered good version{zone_text} (latest is unreadable)"
            ));
        }
        let want = world_key(unusable);
        let mut best: Option<(i64, KnownVersion)> = None;
        for e in std::fs::read_dir(dir).map_err(|e| e.to_string())?.flatten() {
            let version = e.file_name().to_string_lossy().into_owned();
            if world_key(&version) != want {
                continue;
            }
            if let Some((t, k)) = check(&version)
                && best
                    .as_ref()
                    .is_none_or(|(bt, b)| (t, &k.version) > (*bt, &b.version))
            {
                best = Some((t, k));
            }
        }
        best.map(|(_, k)| k).ok_or_else(|| {
            format!(
                "no remembered good version and no good version of the same world ({want}-…){zone_text} \
                 is beside it (another world's version is never used)"
            )
        })
    }
}

impl LatestGrid {
    /// The earth folder.
    fn earth_dir(&self) -> &Path {
        self.latest.parent().unwrap_or(Path::new(""))
    }

    /// `versions/<version>.json` of the earth folder with `spec`'s start.
    fn earth_version_spec(&self, spec: &str, version: &str) -> String {
        let start = split_suffix(spec)
            .2
            .map(|(lat, lon)| start_suffix(lat, lon))
            .unwrap_or_default();
        format!(
            "{}{start}",
            self.earth_dir()
                .join(earth::VERSIONS_DIR)
                .join(format!("{version}.json"))
                .display()
        )
    }

    /// The earth version `version` read from `versions/` and checked (a
    /// trusted signature, the version it names): when it was signed and
    /// what it is; on failure the file's SHA-256 (zero when unread) and
    /// why.
    fn open_earth_version(
        &self,
        version: &str,
        trust: &TrustStore,
        now_unix_s: i64,
    ) -> Result<(i64, KnownVersion), (Sha256Hash, String)> {
        let path = self
            .earth_dir()
            .join(earth::VERSIONS_DIR)
            .join(format!("{version}.json"));
        let bytes = std::fs::read(&path).map_err(|e| {
            (
                ocw_world::manifest::Hex([0; 32]),
                format!("{}: {e}", path.display()),
            )
        })?;
        let sha = ocw_world::manifest::sha256(&bytes);
        let o = earth::open_earth(&bytes, trust, now_unix_s, UnsignedPolicy::Refuse)
            .map_err(|e| (sha, format!("{}: {e}", path.display())))?;
        if o.root.version != version {
            return Err((
                sha,
                format!(
                    "{}: the earth root names version {}",
                    path.display(),
                    o.root.version
                ),
            ));
        }
        Ok((
            o.root.created_unix_s,
            KnownVersion {
                version: version.to_owned(),
                root_sha256: o.sha256,
            },
        ))
    }

    /// An earth whose `latest` is unusable at the start: the remembered
    /// version when it passes, else the newest version in `versions/`
    /// that does.
    fn earth_fallback(&self, trust: &TrustStore, now_unix_s: i64) -> Result<KnownVersion, String> {
        if let Some(r) = self.remembered()
            && let Ok((_, k)) = self.open_earth_version(&r, trust, now_unix_s)
        {
            return Ok(k);
        }
        let dir = self.earth_dir().join(earth::VERSIONS_DIR);
        let mut best: Option<(earth::EarthVersion, KnownVersion)> = None;
        for e in std::fs::read_dir(&dir)
            .map_err(|e| format!("{}: {e}", dir.display()))?
            .flatten()
        {
            let name = e.file_name().to_string_lossy().into_owned();
            let Some(v) = name
                .strip_suffix(".json")
                .and_then(earth::EarthVersion::parse)
            else {
                continue;
            };
            if best.as_ref().is_some_and(|(b, _)| *b >= v) {
                continue;
            }
            if let Ok((_, k)) = self.open_earth_version(&v.to_string(), trust, now_unix_s) {
                best = Some((v, k));
            }
        }
        best.map(|(_, k)| k)
            .ok_or_else(|| "no earth version in versions/ passes the check".to_string())
    }
}

/// The world a version name belongs to: the name before its date
/// (`bf-north-20261219-p00` and `bf-north-20261220` -> `bf-north`); a
/// name without an 8-digit date stays whole (`blackforest-north-2pass`).
/// The signed root has no region id (its `source` lists the data sources,
/// which zone-less far-view roots share across regions, and a far-view-only
/// root has no zone name), so the version name is the identity; a start
/// without a remembered version therefore only falls back inside a naming
/// family.
pub fn world_key(version: &str) -> &str {
    let mut at = 0;
    for part in version.split('-') {
        if part.len() == 8 && part.bytes().all(|b| b.is_ascii_digit()) && at > 0 {
            return &version[..at - 1];
        }
        at += part.len() + 1;
    }
    version
}

/// The `#ZONE` of a world spec (none for an earth start `#LAT,LON`).
fn zone_of(spec: &str) -> Option<&str> {
    spec.rsplit_once('#')
        .map(|(_, z)| z)
        .filter(|z| !z.is_empty() && ocw_worldstore::stream::grid::parse_lat_lon(z).is_none())
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// Whether the grid a loaded world names (`grid`, its `WorldChange.grid`)
/// is `want`'s root: a room opened on the version resolved, not on one a
/// moved `latest` named meanwhile.
pub fn check_opened(
    grid: Option<&ocw_protocol::v1::WorldGridId>,
    want: &KnownVersion,
) -> Result<(), String> {
    let Some(g) = grid else {
        return Err("not a grid world".into());
    };
    if g.root_sha256.as_slice() != want.root_sha256.0.as_slice() {
        return Err(format!(
            "opened another root than version {}'s",
            want.version
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_world::manifest::{RootKeyPair, SigningKeyPair};

    fn now() -> i64 {
        1_800_000_000
    }

    fn key(seed: u8) -> (RootKeyPair, SigningKeyPair) {
        let r = RootKeyPair::from_seed("Fictional grid root", [seed; 32]);
        let s = [seed.wrapping_add(1); 32];
        let cert = r.certify(
            "fictional grid signing",
            SigningKeyPair::public_key_of(s),
            now() - 100,
            now() + 10_000,
        );
        (r, SigningKeyPair::new(s, cert).unwrap())
    }

    fn zone_32n() -> ocw_world::grid::root::RootZone {
        ocw_world::grid::root::RootZone {
            zone: "32N".into(),
            easting0: 0.0,
            northing0: 0.0,
            name: "Fictional".into(),
            origin: (48.0, 8.0),
            tile_size_m: 1000.0,
            samples: 1,
            blocks: Vec::new(),
            routes: Vec::new(),
        }
    }

    /// A far-view-only root of version `v` (no zones), `latest` moved to it.
    fn publish_far(grid: &Path, v: &str, key: &SigningKeyPair) {
        let built = root::build(None, None, v, now() + 5).unwrap();
        std::fs::create_dir_all(grid.join(v)).unwrap();
        std::fs::write(
            grid.join(v).join(root::ROOT_FILE),
            root::to_signed_json(&built.root, key),
        )
        .unwrap();
        std::fs::write(grid.join(root::LATEST_FILE), format!("{v}\n")).unwrap();
    }

    /// Spec 10.71: a newest version without the ride's zone counts as
    /// broken: the start picks the newest one with it, a live update to a
    /// zone-less one is ignored, and no version with the zone is an error.
    #[test]
    fn a_version_without_the_zone_is_skipped() {
        let tmp = tempfile::tempdir().unwrap();
        let grid = tmp.path().join("grid");
        let (rk, k) = key(31);
        let trust = TrustStore::new([rk.public()]);
        publish(&grid, "bf-20261201", &k, false);
        publish_far(&grid, "bf-20261203-p00", &k);
        let spec = format!("{}/latest#32N", grid.display());
        // Start with the zone-less version named: the good one is chosen.
        let mut f = LatestGrid::of(&spec).unwrap();
        let a = f.resolve(None, &trust, now()).unwrap();
        assert_eq!(a.known.version, "bf-20261201");
        assert_eq!(
            a.spec,
            format!("{}/bf-20261201/root.json#32N", grid.display())
        );
        // Live: a newer good one is taken, a later zone-less one ignored.
        publish(&grid, "bf-20261202", &k, false);
        assert_eq!(
            f.resolve(None, &trust, now()).unwrap().known.version,
            "bf-20261202"
        );
        publish_far(&grid, "bf-20261204-p00", &k);
        assert_eq!(
            f.resolve(None, &trust, now()).unwrap().known.version,
            "bf-20261202"
        );
        // Another zone: nothing has it.
        let mut g = LatestGrid::of(&format!("{}/latest#33N", grid.display())).unwrap();
        let e = g.resolve(None, &trust, now()).unwrap_err();
        assert!(e.contains("zone 33N"), "{e}");
    }

    /// A root of version `v` (zone 32N) in `grid/<v>/`, `latest` moved to it.
    fn publish(grid: &Path, v: &str, key: &SigningKeyPair, tamper: bool) {
        let mut built = root::build(None, None, v, now()).unwrap();
        built.root.zones.push(zone_32n());
        let mut json = root::to_signed_json(&built.root, key);
        if tamper {
            json = json.replacen(
                &format!("\"created_unix_s\": {}", now()),
                &format!("\"created_unix_s\": {}", now() + 1),
                1,
            );
        }
        std::fs::create_dir_all(grid.join(v)).unwrap();
        std::fs::write(grid.join(v).join(root::ROOT_FILE), json).unwrap();
        std::fs::write(grid.join(root::LATEST_FILE), format!("{v}\n")).unwrap();
    }

    /// Spec 4.7.4 *The game server follows the newest world version*:
    /// `latest` is read again on every resolve; a tampered, untrusted or
    /// misnamed version is ignored and the last good one stays.
    #[test]
    fn latest_is_followed_and_a_bad_root_is_ignored() {
        let tmp = tempfile::tempdir().unwrap();
        let grid = tmp.path().join("grid");
        let (rk, k) = key(21);
        let (_, stranger) = key(61);
        let trust = TrustStore::new([rk.public()]);
        publish(&grid, "w-20261201", &k, false);
        let spec = format!("{}/latest#32n", grid.display());
        let mut f = LatestGrid::of(&spec).expect("a latest");
        assert!(f.follows(&format!("{}/latest", grid.display())));
        assert!(!f.follows(&format!("{}/w-20261201/root.json", grid.display())));
        let a = f.resolve(None, &trust, now()).unwrap();
        assert_eq!(a.known.version, "w-20261201");
        assert_eq!(
            a.spec,
            format!("{}/w-20261201/root.json#32n", grid.display())
        );
        publish(&grid, "w-20261202", &k, false);
        let b = f.resolve(None, &trust, now()).unwrap();
        assert_eq!(b.known.version, "w-20261202");
        assert_ne!(b.known.root_sha256, a.known.root_sha256);
        for (v, key, tamper) in [("w-20261203", &k, true), ("w-20261204", &stranger, false)] {
            publish(&grid, v, key, tamper);
            let c = f.resolve(None, &trust, now()).unwrap();
            assert_eq!(c, b, "{v} ignored, w-20261202 kept");
        }
        assert_eq!(f.newest().map(|n| n.version.as_str()), Some("w-20261202"));
        let hex = |k: &KnownVersion| k.root_sha256.to_string();
        assert!(f.opened("w-20261201", &hex(&a.known)) && f.opened("w-20261202", &hex(&b.known)));
        assert!(!f.opened("w-20261201", &hex(&b.known)) && !f.opened("w-20261203", &hex(&b.known)));
        // A follower started while `latest` names a bad version falls back
        // to the newest good one (w-20261202 and w-20261201 were signed at the same time;
        // the later name wins).
        let mut fresh = LatestGrid::of(&spec).unwrap();
        assert_eq!(
            fresh.resolve(None, &trust, now()).unwrap().known.version,
            "w-20261202"
        );
        // No good version at all: nothing to give.
        let empty = tmp.path().join("empty").join("grid");
        std::fs::create_dir_all(&empty).unwrap();
        std::fs::write(empty.join("latest"), "w-20261209\n").unwrap();
        let mut none = LatestGrid::of(&format!("{}/latest", empty.display())).unwrap();
        assert!(none.resolve(None, &trust, now()).is_err());
        // Not a latest: a fixed version, a URL.
        assert!(LatestGrid::of(&format!("{}/w-20261201/root.json", grid.display())).is_none());
        assert!(LatestGrid::of("https://files.invalid/worlds/grid/latest").is_none());
    }

    /// A grid with `latest` on a zone-less version of world `bf-north`,
    /// a newer valid version of another world and an older one of the same.
    fn two_worlds(grid: &Path, k: &SigningKeyPair) {
        publish(grid, "bf-north-20261210", k, false);
        // Signed later (created time) than the Black Forest one.
        let mut other = root::build(None, None, "li-utm-20261214-routes", now() + 50).unwrap();
        other.root.zones.push(zone_32n());
        std::fs::create_dir_all(grid.join("li-utm-20261214-routes")).unwrap();
        std::fs::write(
            grid.join("li-utm-20261214-routes").join(root::ROOT_FILE),
            root::to_signed_json(&other.root, k),
        )
        .unwrap();
        publish_far(grid, "bf-north-20261219-p00", k);
    }

    /// The fallback stays with the same world: the newer version of
    /// another region is never chosen.
    #[test]
    fn the_fallback_stays_with_the_same_world() {
        let tmp = tempfile::tempdir().unwrap();
        let grid = tmp.path().join("grid");
        let (rk, k) = key(41);
        let trust = TrustStore::new([rk.public()]);
        two_worlds(&grid, &k);
        let spec = format!("{}/latest#32N", grid.display());
        let mut f = LatestGrid::of(&spec).unwrap();
        let a = f.resolve(None, &trust, now()).unwrap();
        assert_eq!(a.known.version, "bf-north-20261210");
        assert_eq!(world_key("bf-north-20261219-p00"), "bf-north");
        assert_eq!(
            world_key("blackforest-north-2pass"),
            "blackforest-north-2pass"
        );
    }

    /// The remembered version wins, also over a newer one of the same
    /// world, and also when its name is of another naming family.
    #[test]
    fn the_remembered_version_wins() {
        let tmp = tempfile::tempdir().unwrap();
        let grid = tmp.path().join("grid");
        let state = tmp.path().join("state");
        let (rk, k) = key(42);
        let trust = TrustStore::new([rk.public()]);
        publish(&grid, "blackforest-north-2pass", &k, false);
        let spec = format!("{}/latest#32N", grid.display());
        let mut f = LatestGrid::of(&spec).unwrap().with_state_dir(state.clone());
        assert_eq!(
            f.resolve(None, &trust, now()).unwrap().known.version,
            "blackforest-north-2pass"
        );
        two_worlds(&grid, &k);
        publish(&grid, "bf-north-20261215", &k, false);
        publish_far(&grid, "bf-north-20261219-p00", &k);
        let mut again = LatestGrid::of(&spec).unwrap().with_state_dir(state);
        assert_eq!(
            again.resolve(None, &trust, now()).unwrap().known.version,
            "blackforest-north-2pass"
        );
        // A restarted server without the state would have chosen the same world's newest.
        let mut bare = LatestGrid::of(&spec).unwrap();
        assert_eq!(
            bare.resolve(None, &trust, now()).unwrap().known.version,
            "bf-north-20261215"
        );
    }

    /// No remembered and no same-world version: an error, never another region.
    #[test]
    fn no_same_world_version_is_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        let grid = tmp.path().join("grid");
        let (rk, k) = key(43);
        let trust = TrustStore::new([rk.public()]);
        publish(&grid, "li-utm-20261214-routes", &k, false);
        publish_far(&grid, "bf-north-20261219-p00", &k);
        let mut f = LatestGrid::of(&format!("{}/latest#32N", grid.display())).unwrap();
        let e = f.resolve(None, &trust, now()).unwrap_err();
        assert!(e.contains("same world") && e.contains("bf-north"), "{e}");
    }

    /// Spec 4.7.5 *E4d – built*: an earth folder is followed like a
    /// grid's `latest` – named as the folder, its `latest` or its
    /// `root.json`, with the start kept – each version read from
    /// `versions/` with its signature checked; a newer version is taken,
    /// one whose signature fails is ignored (the last good one kept, and
    /// chosen at a fresh start). Made-up earth and keys.
    #[test]
    fn an_earth_folder_is_followed_and_a_bad_version_ignored() {
        use ocw_worldstore::stream::made_up::earth as made_up;
        let tmp = tempfile::tempdir().unwrap();
        let earth = tmp.path().join("worlds").join("earth");
        let t = crate::unix_now_ms() / 1000;
        let (v1, sha1) = made_up::merge(&earth, "vaduz", &made_up::vaduz(), t);
        let trust = made_up::trust();
        let (lat, lon) = made_up::on_road(&made_up::vaduz(), 2000.0);
        let at = start_suffix(lat, lon);
        for spec in [
            format!("{}{at}", earth.display()),
            format!("{}/latest{at}", earth.display()),
            format!("{}/root.json{at}", earth.display()),
        ] {
            assert!(is_earth_spec(&spec), "{spec}");
            let mut f = LatestGrid::of(&spec).unwrap_or_else(|| panic!("{spec} is followed"));
            assert!(f.is_earth());
            let r = f.resolve(None, &trust, t).unwrap();
            assert_eq!(
                r.known,
                KnownVersion {
                    version: v1.clone(),
                    root_sha256: sha1
                }
            );
            // As a path: Windows joins it with its own separator.
            let file = r.spec.strip_suffix(&at).expect("the start kept");
            assert_eq!(
                Path::new(file),
                earth.join("versions").join(format!("{v1}.json")),
                "the version's file"
            );
        }
        // A fixed version is an earth spec, but not followed.
        let fixed = format!("{}/versions/{v1}.json{at}", earth.display());
        assert!(is_earth_spec(&fixed));
        assert!(LatestGrid::of(&fixed).is_none());
        // Another start: the spec's start replaced.
        assert_eq!(
            earth_spec_at(&fixed, 42.5, 1.5),
            format!("{}/versions/{v1}.json#42.500000,1.500000", earth.display())
        );
        let spec = format!("{}/latest{at}", earth.display());
        let mut f = LatestGrid::of(&spec).unwrap();
        f.resolve(None, &trust, t).unwrap();
        // A newer version: taken.
        let (v2, sha2) = made_up::merge(&earth, "andorra", &made_up::andorra(), t + 60);
        let r = f.resolve(None, &trust, t).unwrap();
        assert_eq!(
            (r.known.version.as_str(), r.known.root_sha256),
            (v2.as_str(), sha2)
        );
        assert!(f.opened(&v1, &sha1.to_string()) && f.opened(&v2, &sha2.to_string()));
        // A version whose signature fails: ignored, v2 kept.
        let v3 = earth::EarthVersion::next(earth::EarthVersion::parse(&v2), t + 120).to_string();
        let text = std::fs::read_to_string(earth.join(format!("versions/{v2}.json"))).unwrap();
        let forged = text.replace(
            &format!("\"version\": \"{v2}\""),
            &format!("\"version\": \"{v3}\""),
        );
        assert_ne!(forged, text);
        std::fs::write(earth.join(format!("versions/{v3}.json")), forged).unwrap();
        std::fs::write(earth.join("latest"), format!("{v3}\n")).unwrap();
        assert_eq!(f.resolve(None, &trust, t).unwrap().known.version, v2);
        // A fresh start on it: the newest good version.
        let mut fresh = LatestGrid::of(&spec).unwrap();
        assert_eq!(fresh.resolve(None, &trust, t).unwrap().known.version, v2);
        // A grid's `latest` is not an earth.
        assert!(!is_earth_spec(&format!(
            "{}/grid/latest",
            tmp.path().display()
        )));
    }
}
