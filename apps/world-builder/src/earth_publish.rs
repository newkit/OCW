//! `world-builder earth publish | gc` (spec 4.7.5 *E4d – built*): the
//! earth folder that marge merges and signs, copied to a files site's
//! folder, and the site's old files removed when no kept version names
//! them. Publishing never signs: it checks what marge signed.
//!
//! **Publish** copies the versions of the source folder the site does not
//! have yet, in an order that never shows a reader a root whose files are
//! missing: first the objects (`objects/AA/<sha256>`, only the ones not
//! there yet – a file unchanged between versions is never sent again),
//! then the square manifests, the super-squares, the signed roots of
//! `versions/` (oldest first), and last `root.json` and `latest`, each
//! written to a temporary name and renamed into place. Nothing is ever
//! deleted. A site whose `latest` is newer than the source's is left at
//! it. With `--plan FILE` it writes the same order as lists of paths
//! (JSON) for a copy to another machine (the private kit's rsync).
//!
//! **GC** keeps every `versions/<version>.json` (the pin of a ride and the
//! roots' `previous` chain need them) and the files of the kept versions:
//! the newest `--keep-newest`, those signed within `--keep-days`, the one
//! `latest` and `root.json` name and every `--keep VERSION` (the versions
//! rides and scheduled events pin). Every other file of `supers/`,
//! `manifests/` and `objects/` older than `--min-age-h` (a publish in
//! progress writes its files before the root that names them) is listed,
//! and deleted only with `--delete`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ocw_world::grid::earth::{
    self, EARTH_LATEST_FILE, EARTH_ROOT_FILE, EarthVersion, MANIFESTS_DIR, OBJECTS_DIR,
    OpenedEarth, SUPERS_DIR, VERSIONS_DIR, object_path,
};
use ocw_world::manifest::{Sha256Hash, TrustStore, UnsignedPolicy, sha256};

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// How the signed roots are checked.
#[derive(Clone)]
pub struct Check {
    pub trust: TrustStore,
    /// An intact root without a trusted signature passes with a warning
    /// (trial folders).
    pub allow_unsigned: bool,
}

impl Check {
    fn policy(&self) -> UnsignedPolicy {
        if self.allow_unsigned {
            UnsignedPolicy::Warn
        } else {
            UnsignedPolicy::Refuse
        }
    }
}

/// A file of the earth folder: its path there, size and SHA-256.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Named {
    pub path: String,
    pub size: u64,
    pub sha256: Sha256Hash,
}

/// What one signed version names: its root and every file below it.
#[derive(Debug, Clone)]
pub struct VersionFiles {
    pub root_sha256: Sha256Hash,
    pub supers: Vec<Named>,
    pub manifests: Vec<Named>,
    pub objects: Vec<Named>,
}

/// The versions in `dir/versions/`, oldest first (none: no folder).
pub fn list_versions(dir: &Path) -> Result<Vec<EarthVersion>, String> {
    let d = dir.join(VERSIONS_DIR);
    if !d.is_dir() {
        return Ok(Vec::new());
    }
    let mut out: Vec<EarthVersion> = std::fs::read_dir(&d)
        .map_err(|e| format!("{}: {e}", d.display()))?
        .flatten()
        .filter_map(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            n.strip_suffix(".json").and_then(EarthVersion::parse)
        })
        .collect();
    out.sort();
    Ok(out)
}

fn version_path(v: &EarthVersion) -> String {
    format!("{VERSIONS_DIR}/{v}.json")
}

/// The version a `latest` file in `dir` names, if any.
fn latest_of(dir: &Path) -> Option<EarthVersion> {
    let t = std::fs::read_to_string(dir.join(EARTH_LATEST_FILE)).ok()?;
    EarthVersion::parse(t.trim())
}

/// Version `v` of the earth folder `dir`: its signed root checked, and
/// every super-square and square manifest it names read and checked by
/// size and SHA-256 (the objects are only listed).
pub fn version_files(dir: &Path, v: &EarthVersion, check: &Check) -> Result<VersionFiles, String> {
    let p = dir.join(version_path(v));
    let bytes = std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    let opened = earth::open_earth(&bytes, &check.trust, now_unix(), check.policy())
        .map_err(|e| format!("{}: {e}", p.display()))?;
    if opened.root.version != v.to_string() {
        return Err(format!(
            "{}: the root names version {}",
            p.display(),
            opened.root.version
        ));
    }
    files_below(dir, *v, &opened)
}

fn files_below(dir: &Path, v: EarthVersion, opened: &OpenedEarth) -> Result<VersionFiles, String> {
    let mut out = VersionFiles {
        root_sha256: opened.sha256,
        supers: Vec::new(),
        manifests: Vec::new(),
        objects: Vec::new(),
    };
    let mut seen = BTreeSet::new();
    for s in &opened.root.supers {
        let f = dir.join(&s.path);
        let b = std::fs::read(&f).map_err(|e| format!("version {v}: {}: {e}", f.display()))?;
        let sup = opened
            .super_square(s, &b)
            .map_err(|e| format!("version {v}: {e}"))?;
        out.supers.push(Named {
            path: s.path.clone(),
            size: s.size,
            sha256: s.sha256,
        });
        for r in &sup.squares {
            let f = dir.join(&r.path);
            let b = std::fs::read(&f).map_err(|e| format!("version {v}: {}: {e}", f.display()))?;
            let m = opened
                .manifest(r, &b)
                .map_err(|e| format!("version {v}: {e}"))?;
            out.manifests.push(Named {
                path: r.path.clone(),
                size: r.size,
                sha256: r.sha256,
            });
            for (_, size, sha) in m.files() {
                if seen.insert(sha) {
                    out.objects.push(Named {
                        path: object_path(&sha),
                        size,
                        sha256: sha,
                    });
                }
            }
        }
    }
    Ok(out)
}

// --- publish -------------------------------------------------------------------------

/// The order of a publish: each phase complete before the next starts.
pub const PHASES: [&str; 5] = ["objects", "manifests", "supers", "versions", "root"];

/// What a publish sends, phase by phase (paths relative to the earth
/// folder), for the versions it publishes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PublishPlan {
    /// The versions published, oldest first.
    pub versions: Vec<String>,
    /// The newest version and its root file's SHA-256: what `root.json`
    /// and `latest` name at the end.
    pub newest: Option<(String, Sha256Hash)>,
    /// Per phase of [`PHASES`]: (path, size).
    pub phases: BTreeMap<&'static str, Vec<(String, u64)>>,
}

impl PublishPlan {
    /// The plan as JSON (`--plan FILE`): `{"version", "root_sha256",
    /// "versions", "phases": [{"name", "files": [...]}, …]}`, the phases in
    /// their order – copy each phase completely (files already there by
    /// name are the same: every name is its content's SHA-256, or a signed
    /// version) before the next; `root.json` (the bytes of
    /// `root_json_from`) and `latest` (the version and a newline) last,
    /// each renamed into place; no root phase when the site is newer.
    pub fn to_json(&self) -> String {
        let phases: Vec<serde_json::Value> = PHASES
            .iter()
            .map(|n| {
                serde_json::json!({
                    "name": n,
                    "files": self.phases.get(n).map(|f| f.iter().map(|(p, _)| p.clone()).collect::<Vec<_>>()).unwrap_or_default(),
                    "bytes": self.phases.get(n).map(|f| f.iter().map(|(_, s)| s).sum::<u64>()).unwrap_or(0),
                })
            })
            .collect();
        serde_json::to_string_pretty(&serde_json::json!({
            "version": self.newest.as_ref().map(|n| n.0.clone()),
            // The root phase: `root.json` gets this file's bytes (the
            // source's `root.json` may have moved on), `latest` the version.
            "root_json_from": self.newest.as_ref().map(|n| format!("{VERSIONS_DIR}/{}.json", n.0)),
            "root_sha256": self.newest.as_ref().map(|n| n.1.to_string()),
            "versions": self.versions,
            "phases": phases,
        }))
        .expect("serialisable")
            + "\n"
    }
}

/// What [`publish`] did (or, in a dry run, would do).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PublishReport {
    pub versions: Vec<String>,
    /// Files written per phase, and those already there.
    pub written: BTreeMap<&'static str, usize>,
    pub had: usize,
    pub bytes_written: u64,
    /// `root.json` and `latest` moved to this version.
    pub root_moved_to: Option<String>,
}

/// Plans the publish of `src`'s versions that `dest` does not have
/// (`dest` none: those above `after`, or all).
pub fn plan(
    src: &Path,
    dest: Option<&Path>,
    after: Option<&EarthVersion>,
    check: &Check,
) -> Result<PublishPlan, String> {
    let have: BTreeSet<EarthVersion> = match dest {
        Some(d) => list_versions(d)?.into_iter().collect(),
        None => BTreeSet::new(),
    };
    let all = list_versions(src)?;
    if all.is_empty() {
        return Err(format!(
            "{}: no versions/ – not an earth folder (world-builder earth merge first)",
            src.display()
        ));
    }
    let newest_src = all.last().copied();
    let root_v = read_root_version(src, check)?;
    if Some(root_v) != newest_src {
        return Err(format!(
            "{}: root.json is version {root_v}, the newest in versions/ is {} – a merge may be running; try again",
            src.display(),
            newest_src.map(|v| v.to_string()).unwrap_or_default()
        ));
    }
    let todo: Vec<EarthVersion> = all
        .into_iter()
        .filter(|v| !have.contains(v) && after.is_none_or(|a| v > a))
        .collect();
    let mut p = PublishPlan::default();
    let mut seen = BTreeSet::new();
    let mut add = |p: &mut PublishPlan, phase: &'static str, n: &Named| {
        if seen.insert(n.path.clone()) {
            p.phases
                .entry(phase)
                .or_default()
                .push((n.path.clone(), n.size));
        }
    };
    for v in &todo {
        let f = version_files(src, v, check)?;
        for n in &f.objects {
            add(&mut p, "objects", n);
        }
        for n in &f.manifests {
            add(&mut p, "manifests", n);
        }
        for n in &f.supers {
            add(&mut p, "supers", n);
        }
        let vp = version_path(v);
        let size = std::fs::metadata(src.join(&vp)).map_or(0, |m| m.len());
        p.phases.entry("versions").or_default().push((vp, size));
        p.versions.push(v.to_string());
        p.newest = Some((v.to_string(), f.root_sha256));
    }
    if let Some((v, _)) = &p.newest {
        let dest_latest = dest.and_then(latest_of);
        let newer = EarthVersion::parse(v).expect("a version");
        if dest_latest.is_none_or(|d| d < newer) {
            let size = |n: &str| std::fs::metadata(src.join(n)).map_or(0, |m| m.len());
            p.phases.insert(
                "root",
                vec![
                    (EARTH_ROOT_FILE.to_string(), size(EARTH_ROOT_FILE)),
                    (EARTH_LATEST_FILE.to_string(), size(EARTH_LATEST_FILE)),
                ],
            );
        }
    }
    Ok(p)
}

fn read_root_version(dir: &Path, check: &Check) -> Result<EarthVersion, String> {
    let p = dir.join(EARTH_ROOT_FILE);
    let b = std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    let o = earth::open_earth(&b, &check.trust, now_unix(), check.policy())
        .map_err(|e| format!("{}: {e}", p.display()))?;
    EarthVersion::parse(&o.root.version)
        .ok_or_else(|| format!("{}: not an earth version", p.display()))
}

/// Copies `rel` from `src` to `dest` through a temporary name (a reader
/// never sees half a file); checks size and, where named, the SHA-256.
fn copy_in(
    src: &Path,
    dest: &Path,
    rel: &str,
    size: u64,
    sha: Option<Sha256Hash>,
) -> Result<u64, String> {
    let from = src.join(rel);
    let data = std::fs::read(&from).map_err(|e| format!("{}: {e}", from.display()))?;
    if (size > 0 && data.len() as u64 != size) || sha.is_some_and(|s| sha256(&data) != s) {
        return Err(format!(
            "{}: does not match its size and SHA-256",
            from.display()
        ));
    }
    write_in(dest, rel, &data)
}

/// Writes `bytes` to `dest/rel` through a temporary name.
fn write_in(dest: &Path, rel: &str, bytes: &[u8]) -> Result<u64, String> {
    let to = dest.join(rel);
    if let Some(d) = to.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    let tmp = to.with_file_name(format!(
        ".{}.tmp.{}",
        to.file_name().map_or("f".into(), |n| n.to_string_lossy()),
        std::process::id()
    ));
    std::fs::write(&tmp, bytes).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &to).map_err(|e| format!("{}: {e}", to.display()))?;
    Ok(bytes.len() as u64)
}

/// Publishes `src` to `dest` (see the module docs); `dry_run`: only
/// counts. `after_write` is called with each path once it is in place
/// (tests: a reader between any two writes).
pub fn publish(
    src: &Path,
    dest: &Path,
    check: &Check,
    dry_run: bool,
    after_write: &mut dyn FnMut(&str),
) -> Result<PublishReport, String> {
    let p = plan(src, Some(dest), None, check)?;
    let mut rep = PublishReport {
        versions: p.versions.clone(),
        ..PublishReport::default()
    };
    let shas: BTreeMap<String, Sha256Hash> = p
        .versions
        .iter()
        .flat_map(|v| {
            let v = EarthVersion::parse(v).expect("a version");
            version_files(src, &v, check)
                .map(|f| {
                    f.objects
                        .into_iter()
                        .chain(f.manifests)
                        .chain(f.supers)
                        .map(|n| (n.path, n.sha256))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        })
        .collect();
    for phase in PHASES {
        for (rel, size) in p.phases.get(phase).map(Vec::as_slice).unwrap_or(&[]) {
            let immutable = phase != "root";
            if immutable && dest.join(rel).is_file() {
                rep.had += 1;
                continue;
            }
            *rep.written.entry(phase).or_default() += 1;
            if dry_run {
                rep.bytes_written += size;
                continue;
            }
            rep.bytes_written += if immutable {
                copy_in(src, dest, rel, *size, shas.get(rel).copied())?
            } else {
                // `root.json` is the newest published version's file (not
                // the source's `root.json`, which a merge may have moved
                // on meanwhile), `latest` names it.
                let (v, sha) = p.newest.as_ref().expect("a newest version");
                let bytes = if rel == EARTH_ROOT_FILE {
                    let from = src.join(format!("{VERSIONS_DIR}/{v}.json"));
                    let b = std::fs::read(&from).map_err(|e| format!("{}: {e}", from.display()))?;
                    if sha256(&b) != *sha {
                        return Err(format!("{}: changed during the publish", from.display()));
                    }
                    b
                } else {
                    format!("{v}\n").into_bytes()
                };
                write_in(dest, rel, &bytes)?
            };
            after_write(rel);
        }
    }
    if p.phases.contains_key("root") {
        rep.root_moved_to = p.newest.map(|(v, _)| v);
    }
    Ok(rep)
}

// --- gc ------------------------------------------------------------------------------

/// What the GC keeps.
#[derive(Debug, Clone)]
pub struct GcRule {
    /// The newest this many versions.
    pub keep_newest: usize,
    /// Versions signed within this many days.
    pub keep_days: u64,
    /// These versions (pinned by rides and scheduled events).
    pub keep: Vec<String>,
    /// Files younger than this are never removed (a publish in progress).
    pub min_age: Duration,
}

impl Default for GcRule {
    fn default() -> Self {
        Self {
            keep_newest: 3,
            keep_days: 14,
            keep: Vec::new(),
            min_age: Duration::from_secs(24 * 3600),
        }
    }
}

/// What [`gc`] found (and removed with `delete`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GcReport {
    pub kept: Vec<String>,
    /// Versions whose files may go (their `versions/` file stays).
    pub not_kept: Vec<String>,
    /// Files no kept version names: (path, size).
    pub removable: Vec<(String, u64)>,
    /// Files no kept version names, left for being younger than the rule.
    pub too_young: usize,
    pub removed: usize,
    pub bytes_removed: u64,
}

fn walk(dir: &Path, base: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, base, out);
        } else if let Ok(r) = p.strip_prefix(base) {
            out.push(r.to_path_buf());
        }
    }
}

/// The GC of the earth folder `dir` (see the module docs) at `now_unix_s`.
pub fn gc(
    dir: &Path,
    rule: &GcRule,
    check: &Check,
    delete: bool,
    now_unix_s: i64,
) -> Result<GcReport, String> {
    let all = list_versions(dir)?;
    if all.is_empty() {
        return Err(format!(
            "{}: no versions/ – not an earth folder",
            dir.display()
        ));
    }
    let mut keep: BTreeSet<EarthVersion> =
        all.iter().rev().take(rule.keep_newest).copied().collect();
    for k in &rule.keep {
        let v =
            EarthVersion::parse(k).ok_or_else(|| format!("--keep {k}: not an earth version"))?;
        if !all.contains(&v) {
            return Err(format!("--keep {k}: no such version in versions/"));
        }
        keep.insert(v);
    }
    if let Some(v) = latest_of(dir) {
        keep.insert(v);
    }
    keep.insert(read_root_version(dir, check)?);
    let since = now_unix_s - (rule.keep_days as i64) * 86_400;
    let mut live: BTreeSet<String> = BTreeSet::new();
    let mut rep = GcReport::default();
    for v in &all {
        let p = dir.join(version_path(v));
        let b = std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        let o = earth::open_earth(&b, &check.trust, now_unix(), check.policy())
            .map_err(|e| format!("{}: {e}", p.display()))?;
        if o.root.created_unix_s >= since {
            keep.insert(*v);
        }
        if !keep.contains(v) {
            rep.not_kept.push(v.to_string());
            continue;
        }
        // A kept version must be whole: never remove anything on a guess.
        let f = files_below(dir, *v, &o)?;
        rep.kept.push(v.to_string());
        live.extend(
            f.objects
                .into_iter()
                .chain(f.manifests)
                .chain(f.supers)
                .map(|n| n.path),
        );
    }
    let mut files = Vec::new();
    for sub in [SUPERS_DIR, MANIFESTS_DIR, OBJECTS_DIR] {
        walk(&dir.join(sub), dir, &mut files);
    }
    files.sort();
    let now = SystemTime::now();
    for f in files {
        let rel = f.to_string_lossy().replace('\\', "/");
        if live.contains(&rel) {
            continue;
        }
        let full = dir.join(&f);
        let Ok(meta) = std::fs::metadata(&full) else {
            continue;
        };
        let age = meta
            .modified()
            .ok()
            .and_then(|m| now.duration_since(m).ok())
            .unwrap_or_default();
        if age < rule.min_age {
            rep.too_young += 1;
            continue;
        }
        if delete {
            std::fs::remove_file(&full).map_err(|e| format!("{}: {e}", full.display()))?;
            rep.removed += 1;
            rep.bytes_removed += meta.len();
        }
        rep.removable.push((rel, meta.len()));
    }
    Ok(rep)
}

#[cfg(test)]
mod tests;
