//! The game server follows the newest world version (spec 4.7.4 *The
//! game server follows the newest world version*, stage 1): a server
//! started on a grid's `latest` (`--world …/grid/latest[#ZONE]`) reads
//! the version `latest` names and that version's signed root whenever a
//! room opens, and opens the room on it; every room keeps the version it
//! opened on. A version whose root fails the signature check is ignored
//! (logged once) and the last good version is used.
//!
//! Reads the server's own files (the files site's grid folder on the
//! server's disk); native only.

use std::path::{Path, PathBuf};

use ocw_world::grid::root;
use ocw_world::manifest::{Sha256Hash, TrustStore, UnsignedPolicy};
use ocw_worldstore::stream::grid::{IndexKind, source_of, version_spec};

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
}

impl LatestGrid {
    /// `spec` names a grid's `latest` file on this computer
    /// (`…/grid/latest`, with an optional `#ZONE`); `None` for anything
    /// else (a fixed version's root, a package, a URL).
    pub fn of(spec: &str) -> Option<Self> {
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
        })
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
        match self.read(trust, now_unix_s) {
            Ok(known) => {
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
                "{}: no version with a root signed by a trusted key",
                self.latest.display()
            )
        })?;
        let spec = version_spec(&spec, &known.version)
            .ok_or_else(|| format!("{spec}: not a grid's latest"))?;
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
    ) -> Result<KnownVersion, ((String, Sha256Hash), String)> {
        let unread = |v: &str, e: String| ((v.to_owned(), ocw_world::manifest::Hex([0; 32])), e);
        let text = std::fs::read_to_string(&self.latest)
            .map_err(|e| unread("?", format!("{}: {e}", self.latest.display())))?;
        let version = root::read_latest(&text).map_err(|e| unread("?", e))?;
        let dir = self.latest.parent().unwrap_or(Path::new(""));
        let path = dir.join(&version).join(root::ROOT_FILE);
        let bytes = std::fs::read(&path)
            .map_err(|e| unread(&version, format!("{}: {e}", path.display())))?;
        let sha = ocw_world::manifest::sha256(&bytes);
        let refused = |e: String| ((version.clone(), sha), e);
        // Already checked: the same root as the last good version.
        if let Some(g) = &self.good
            && g.version == version
            && g.root_sha256 == sha
        {
            return Ok(g.clone());
        }
        let opened = root::open_root(&bytes, trust, now_unix_s, UnsignedPolicy::Refuse)
            .map_err(|e| refused(format!("{}: {e}", path.display())))?;
        if opened.root.version != version {
            return Err(refused(format!(
                "{}: the root names version {}",
                path.display(),
                opened.root.version
            )));
        }
        Ok(KnownVersion {
            version,
            root_sha256: opened.sha256,
        })
    }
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

    /// A root of version `v` (no zones) in `grid/<v>/`, `latest` moved to it.
    fn publish(grid: &Path, v: &str, key: &SigningKeyPair, tamper: bool) {
        let built = root::build(None, None, v, now()).unwrap();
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
        publish(&grid, "v1", &k, false);
        let spec = format!("{}/latest#32n", grid.display());
        let mut f = LatestGrid::of(&spec).expect("a latest");
        assert!(f.follows(&format!("{}/latest", grid.display())));
        assert!(!f.follows(&format!("{}/v1/root.json", grid.display())));
        let a = f.resolve(None, &trust, now()).unwrap();
        assert_eq!(a.known.version, "v1");
        assert_eq!(a.spec, format!("{}/v1/root.json#32n", grid.display()));
        publish(&grid, "v2", &k, false);
        let b = f.resolve(None, &trust, now()).unwrap();
        assert_eq!(b.known.version, "v2");
        assert_ne!(b.known.root_sha256, a.known.root_sha256);
        for (v, key, tamper) in [("v3", &k, true), ("v4", &stranger, false)] {
            publish(&grid, v, key, tamper);
            let c = f.resolve(None, &trust, now()).unwrap();
            assert_eq!(c, b, "{v} ignored, v2 kept");
        }
        assert_eq!(f.newest().map(|n| n.version.as_str()), Some("v2"));
        let hex = |k: &KnownVersion| k.root_sha256.to_string();
        assert!(f.opened("v1", &hex(&a.known)) && f.opened("v2", &hex(&b.known)));
        assert!(!f.opened("v1", &hex(&b.known)) && !f.opened("v3", &hex(&b.known)));
        // A follower that never saw a good version has none to give.
        let mut fresh = LatestGrid::of(&spec).unwrap();
        assert!(fresh.resolve(None, &trust, now()).is_err());
        // Not a latest: a fixed version, a URL.
        assert!(LatestGrid::of(&format!("{}/v1/root.json", grid.display())).is_none());
        assert!(LatestGrid::of("https://files.invalid/worlds/grid/latest").is_none());
    }
}
