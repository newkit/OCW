//! Format revisions of the streamed world's files and the minimum app
//! version (spec 4.7.5 *E4a – built*).
//!
//! **Forward compatible.** The index files a ride parses – the root
//! manifest, the square (block) manifests, `grid.json`, `lod.json`, the
//! route list in the root, the join info – ignore fields they do not
//! know: a newer builder only adds fields, and an older app reads what it
//! knows. The signed content stays checked over its exact bytes (the
//! root's signature over the raw `signed` JSON, every other file by its
//! size and SHA-256 in the manifest above it), never over a re-serialised
//! copy, so an ignored field is still covered by the signature.
//!
//! **Minimum app version.** Where a newer world changes the *meaning* of
//! what an older app reads (a field it must not ignore, a new file format
//! it must read), the builder writes `min_app` into the root and / or the
//! square manifest: the oldest app version that reads every revision the
//! file uses ([`REVISIONS`], the one table of them). An app older than it
//! refuses the world with [`NeedsUpdate`]'s message – "This world needs
//! Open Cycling World X.Y or newer – please update" – which both apps show
//! where a world's load error appears ([`update_notice`] finds it in an
//! error chain). `min_app` is checked before the rest of the file is
//! parsed, so it works even when a newer field's type would not parse.
//!
//! `min_app` is written **only when needed**: when the revisions a file
//! uses need a newer app than [`LAST_APP_WITHOUT_MIN_APP`] (0.2.14, the
//! last app that does not check it). Every app that checks `min_app`
//! reads everything 0.2.14 reads, so a lower value would tell no reader
//! anything – and 0.2.14's square manifests and `lod.json` still refuse
//! any field they do not know, so writing one there would lock those
//! apps out for nothing.
//!
//! Formats that name themselves by a magic (`OCWBLK03`, `OCWTILE1`,
//! `OCWNAME1`) refuse an unknown newer magic with the same wording
//! ([`NeedsUpdate::newer`]); the manifest listing such a file carries the
//! `min_app` of its revision, so an app that checks it says which version
//! it needs before fetching the file.
//!
//! Pure and wasm-safe.

use std::cmp::Ordering;
use std::fmt;

use serde::Deserialize;

/// A release of the apps: `major.minor.patch` (a pre-release or build
/// suffix is ignored: `0.2.15-rc1` counts as `0.2.15`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AppVersion {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

impl AppVersion {
    pub const fn new(major: u32, minor: u32, patch: u32) -> Self {
        Self {
            major,
            minor,
            patch,
        }
    }

    /// "0.2.15", "0.3" (patch 0), "1" (minor and patch 0).
    pub fn parse(s: &str) -> Option<Self> {
        let core = s.trim().split(['-', '+']).next()?;
        let mut it = core.split('.');
        let num = |p: Option<&str>| -> Option<Option<u32>> {
            match p {
                None => Some(None),
                Some(t) if !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()) => {
                    t.parse().ok().map(Some)
                }
                Some(_) => None,
            }
        };
        let major = num(it.next())??;
        let minor = num(it.next())?.unwrap_or(0);
        let patch = num(it.next())?.unwrap_or(0);
        it.next()
            .is_none()
            .then_some(Self::new(major, minor, patch))
    }

    /// The version of this build (the workspace's `Cargo.toml`).
    pub fn this_build() -> Self {
        Self::parse(env!("CARGO_PKG_VERSION")).expect("the crate's version is a semver")
    }

    /// What this build reads: its own version, or the newest revision of
    /// its table if that is higher – a build made between two releases
    /// still carries the last release's number but already reads the
    /// revisions added for the next one.
    pub fn reads_up_to() -> Self {
        REVISIONS
            .iter()
            .map(|r| r.since_app)
            .fold(Self::this_build(), Ord::max)
    }
}

impl Ord for AppVersion {
    fn cmp(&self, o: &Self) -> Ordering {
        (self.major, self.minor, self.patch).cmp(&(o.major, o.minor, o.patch))
    }
}

impl PartialOrd for AppVersion {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

impl fmt::Display for AppVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.patch == 0 {
            write!(f, "{}.{}", self.major, self.minor)
        } else {
            write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
        }
    }
}

/// A change of the streamed world's files that an older app cannot read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Revision {
    /// A short name (logs, tests).
    pub id: &'static str,
    /// The first app release that reads it.
    pub since_app: AppVersion,
    /// What changed, and in which file.
    pub what: &'static str,
}

/// The routes of a zone in the root (`zones[].routes`, spec 4.7.4 *The
/// route list in the root*): apps before 0.2.13 refuse such a root.
pub const ROOT_ROUTES: Revision = Revision {
    id: "root-routes",
    since_app: AppVersion::new(0, 2, 13),
    what: "root.json: a zone's route list (apps before refuse unknown root fields)",
};

/// The 8 km graph blocks with their own numbering (`OCWBLK03`, spec 4.7.5
/// E1 part 2).
pub const KEYED_BLOCKS: Revision = Revision {
    id: "blocks-ocwblk03",
    since_app: AppVersion::new(0, 2, 14),
    what: ".ocwblock: OCWBLK03, 8 km blocks numbered by vertex key",
};

/// The name index beside the square manifests (`names[]`, spec 4.7.5
/// *E4's name index*); apps before ignore it (the root's unknown fields
/// are ignored since 0.2.13).
pub const ROOT_NAMES: Revision = Revision {
    id: "root-names",
    since_app: AppVersion::new(0, 2, 14),
    what: "root.json: the name index per square and level (ignored by apps before)",
};

/// Every index ignores unknown fields and checks `min_app` (spec 4.7.5
/// E4a): a square manifest or `lod.json` with a field 0.2.14 does not
/// know needs this (0.2.14 refuses such a file).
pub const LENIENT_INDEXES: Revision = Revision {
    id: "lenient-indexes",
    since_app: AppVersion::new(0, 2, 15),
    what: "square manifests, lod.json: new fields (0.2.14 refuses unknown fields there)",
};

/// The earth root (spec 4.7.5 *E4b – built*): `earth/root.json`, its
/// super-squares and square manifests with the earth's fields. Apps
/// before 0.2.15 do not read it at all (they ride the per-region roots,
/// published beside it until 0.2.15); its `min_app` says so to any reader.
pub const EARTH_ROOT: Revision = Revision {
    id: "earth-root",
    since_app: AppVersion::new(0, 2, 15),
    what: "earth/root.json: the earth root and its super-squares",
};

/// Every revision, oldest first: the one table the builder and the
/// readers share. Only changes an older app cannot read belong here: an
/// optional section older readers skip (e.g. the bridges' cut railings
/// `BRRL`, drawn full length by an app that does not know it) needs no
/// revision and no `min_app`. A new revision gets the release it ships in (the next
/// one while it is being built: [`AppVersion::reads_up_to`]).
pub const REVISIONS: &[Revision] = &[
    ROOT_ROUTES,
    KEYED_BLOCKS,
    ROOT_NAMES,
    LENIENT_INDEXES,
    EARTH_ROOT,
];

/// The last app release that does not check `min_app`.
pub const LAST_APP_WITHOUT_MIN_APP: AppVersion = AppVersion::new(0, 2, 14);

/// The `min_app` a file using `revisions` gets: the newest of their
/// releases, or `None` when every app that checks `min_app` reads them
/// all (see the module docs).
pub fn min_app_for<'a>(revisions: impl IntoIterator<Item = &'a Revision>) -> Option<String> {
    revisions
        .into_iter()
        .map(|r| r.since_app)
        .max()
        .filter(|v| *v > LAST_APP_WITHOUT_MIN_APP)
        .map(|v| v.to_string())
}

/// The start of every "please update" message (what [`update_notice`]
/// looks for).
pub const NEEDS_PREFIX: &str = "This world needs ";
/// The end of every "please update" message.
pub const NEEDS_SUFFIX: &str = " – please update";

/// A world this app is too old for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NeedsUpdate {
    /// The release it needs, when the file says (`min_app`).
    pub min_app: Option<String>,
    /// What this app could not read (logs; not in the rider's notice).
    pub detail: String,
}

impl NeedsUpdate {
    /// A file in a format this app does not know (a newer magic or format
    /// number, no `min_app` to say which release reads it).
    pub fn newer(detail: impl Into<String>) -> Self {
        Self {
            min_app: None,
            detail: detail.into(),
        }
    }

    /// The rider's notice alone: "This world needs Open Cycling World
    /// 0.2.15 or newer – please update".
    pub fn notice(&self) -> String {
        match &self.min_app {
            Some(v) => format!("{NEEDS_PREFIX}Open Cycling World {v} or newer{NEEDS_SUFFIX}"),
            None => format!("{NEEDS_PREFIX}a newer version of Open Cycling World{NEEDS_SUFFIX}"),
        }
    }
}

impl fmt::Display for NeedsUpdate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.detail.is_empty() {
            f.write_str(&self.notice())
        } else {
            write!(f, "{} ({})", self.notice(), self.detail)
        }
    }
}

impl From<NeedsUpdate> for String {
    fn from(e: NeedsUpdate) -> String {
        e.to_string()
    }
}

/// Checks a file's `min_app` against this build: absent = any app; a
/// value this build cannot parse counts as newer (a later release may
/// write it in a form this one does not know).
pub fn check_min_app(min_app: Option<&str>, what: &str) -> Result<(), NeedsUpdate> {
    check_min_app_against(min_app, what, AppVersion::reads_up_to())
}

/// [`check_min_app`] for an app that reads up to `app` (tests).
pub fn check_min_app_against(
    min_app: Option<&str>,
    what: &str,
    app: AppVersion,
) -> Result<(), NeedsUpdate> {
    let Some(raw) = min_app else {
        return Ok(());
    };
    match AppVersion::parse(raw) {
        Some(v) if v <= app => Ok(()),
        Some(v) => Err(NeedsUpdate {
            min_app: Some(v.to_string()),
            detail: format!(
                "{what}: min_app {raw}, this app is {}",
                AppVersion::this_build()
            ),
        }),
        None => Err(NeedsUpdate::newer(format!("{what}: min_app {raw:?}"))),
    }
}

#[derive(Deserialize)]
struct MinAppProbe {
    #[serde(default)]
    min_app: Option<serde_json::Value>,
}

/// Checks the `min_app` of a JSON object before the rest of it is parsed
/// (a newer file may change a field so that this app cannot parse it; it
/// still gets the update message). Text that is no JSON object passes –
/// the full parse reports it.
pub fn check_json_min_app(json: &str, what: &str) -> Result<(), NeedsUpdate> {
    let Ok(p) = serde_json::from_str::<MinAppProbe>(json) else {
        return Ok(());
    };
    match p.min_app {
        None | Some(serde_json::Value::Null) => Ok(()),
        Some(serde_json::Value::String(s)) => check_min_app(Some(&s), what),
        Some(other) => Err(NeedsUpdate::newer(format!("{what}: min_app {other}"))),
    }
}

/// The rider's "please update" notice inside an error chain (a load
/// error with URLs and prefixes before it), if it is one.
pub fn update_notice(error: &str) -> Option<String> {
    let start = error.find(NEEDS_PREFIX)?;
    let rest = &error[start..];
    let end = rest.find(NEEDS_SUFFIX)? + NEEDS_SUFFIX.len();
    Some(rest[..end].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_parse_compare_and_print() {
        let v = |s| AppVersion::parse(s).unwrap();
        assert_eq!(v("0.2.15"), AppVersion::new(0, 2, 15));
        assert_eq!(v("0.3"), AppVersion::new(0, 3, 0));
        assert_eq!(v("1"), AppVersion::new(1, 0, 0));
        assert_eq!(v("0.2.15-rc1"), AppVersion::new(0, 2, 15));
        assert!(v("0.2.9") < v("0.2.10"));
        assert!(v("0.10") > v("0.9.99"));
        for bad in ["", "x", "0..1", "0.2.3.4", "0.-1", " "] {
            assert_eq!(AppVersion::parse(bad), None, "{bad:?}");
        }
        assert_eq!(v("0.3.0").to_string(), "0.3");
        assert_eq!(v("0.2.15").to_string(), "0.2.15");
        assert!(AppVersion::reads_up_to() >= AppVersion::this_build());
        assert!(AppVersion::reads_up_to() >= LENIENT_INDEXES.since_app);
    }

    #[test]
    fn the_revision_table_is_in_order_and_min_app_is_written_only_when_needed() {
        assert!(
            REVISIONS
                .windows(2)
                .all(|w| w[0].since_app <= w[1].since_app)
        );
        let mut ids: Vec<_> = REVISIONS.iter().map(|r| r.id).collect();
        ids.dedup();
        assert_eq!(ids.len(), REVISIONS.len());
        // Nothing, or only what 0.2.14 reads: no min_app.
        assert_eq!(min_app_for([]), None);
        assert_eq!(
            min_app_for([&ROOT_ROUTES, &KEYED_BLOCKS, &ROOT_NAMES]),
            None
        );
        // A revision after 0.2.14: its release.
        assert_eq!(
            min_app_for([&ROOT_ROUTES, &LENIENT_INDEXES]).as_deref(),
            Some("0.2.15")
        );
        let later = Revision {
            id: "made-up",
            since_app: AppVersion::new(0, 4, 0),
            what: "a made-up later revision",
        };
        assert_eq!(
            min_app_for([&LENIENT_INDEXES, &later]).as_deref(),
            Some("0.4")
        );
    }

    #[test]
    fn min_app_above_the_app_asks_for_an_update() {
        let app = AppVersion::new(0, 2, 15);
        assert!(check_min_app_against(None, "root", app).is_ok());
        assert!(check_min_app_against(Some("0.2.15"), "root", app).is_ok());
        assert!(check_min_app_against(Some("0.1"), "root", app).is_ok());
        let e = check_min_app_against(Some("0.3"), "root", app).unwrap_err();
        assert_eq!(
            e.notice(),
            "This world needs Open Cycling World 0.3 or newer – please update"
        );
        let e = check_min_app_against(Some("next"), "root", app).unwrap_err();
        assert_eq!(
            e.notice(),
            "This world needs a newer version of Open Cycling World – please update"
        );
        // In an error chain the notice is found again.
        let chain = format!("https://example.test/grid/v1/root.json: root manifest: {e}");
        assert_eq!(update_notice(&chain), Some(e.notice()));
        assert_eq!(update_notice("root manifest: not UTF-8"), None);
    }

    #[test]
    fn min_app_is_checked_before_the_rest_of_the_json() {
        // A field this app would not parse: still the update message.
        let json = r#"{"format": "two", "min_app": "999.0"}"#;
        let e = check_json_min_app(json, "root").unwrap_err();
        assert_eq!(e.min_app.as_deref(), Some("999.0"));
        assert!(check_json_min_app(r#"{"format": 1}"#, "root").is_ok());
        assert!(check_json_min_app(r#"{"min_app": null}"#, "root").is_ok());
        assert!(check_json_min_app(r#"{"min_app": 3}"#, "root").is_err());
        assert!(check_json_min_app("not json", "root").is_ok());
    }
}
