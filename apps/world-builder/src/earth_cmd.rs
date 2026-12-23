//! `world-builder earth merge | verify` (spec 4.7.5 *E4b – built*): the
//! earth root's writer – a region's freshly signed version merged into the
//! earth folder (`ocw_world::grid::earth`), its files stored by content,
//! the root signed – under a lock, on marge only; and its reader's checks
//! from the command line.
//!
//! **One writer at a time:** `EARTH/.merge.lock` is made with
//! `create_new`; a second merge waits up to `--wait` seconds, then fails
//! naming the holder. A lock is stale – and cleared – when it is older
//! than `--stale-after` (default 2 h; a merge takes minutes) or when its
//! process is gone (same machine label, no `/proc/PID`).
//!
//! **marge only** (decided 2026-12-20): the merge refuses to run unless
//! `OCW_EARTH_SIGNER=marge` is set (`scripts/earth-merge.sh` sets it when
//! it runs the merge there) or `--anywhere` is given (tests, trials on a
//! scratch folder).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ocw_world::grid::earth::{
    self, BuiltStamp, EARTH_LATEST_FILE, EARTH_ROOT_FILE, RegionSquares, VERSIONS_DIR,
};
use ocw_world::grid::root::{self, BlockManifest};
use ocw_world::manifest::{SigningKeyPair, TrustStatus, TrustStore, UnsignedPolicy, sha256};

/// The lock file in the earth folder.
pub const LOCK_FILE: &str = ".merge.lock";
/// The machine that merges and signs the earth root.
pub const SIGNER_MACHINE: &str = "marge";
/// The environment variable naming the machine the merge runs on.
pub const SIGNER_ENV: &str = "OCW_EARTH_SIGNER";

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// The process's peak memory so far, for the merge's report (MB, Linux;
/// `None` elsewhere).
fn peak_memory_mb() -> Option<f64> {
    let t = std::fs::read_to_string("/proc/self/status").ok()?;
    let kb = t.lines().find_map(|l| l.strip_prefix("VmHWM:"))?;
    let kb: f64 = kb.trim().trim_end_matches("kB").trim().parse().ok()?;
    Some(kb / 1024.0)
}

/// The merge's lock: held while the value lives.
#[derive(Debug)]
pub struct EarthLock {
    path: PathBuf,
}

#[derive(Debug, Clone, PartialEq)]
struct LockInfo {
    pid: u32,
    holder: String,
    since: i64,
}

impl LockInfo {
    fn text(&self) -> String {
        format!(
            "pid {}\nholder {}\nsince {}\n",
            self.pid, self.holder, self.since
        )
    }

    fn parse(t: &str) -> Option<Self> {
        let mut pid = None;
        let mut holder = None;
        let mut since = None;
        for l in t.lines() {
            match l.split_once(' ') {
                Some(("pid", v)) => pid = v.trim().parse().ok(),
                Some(("holder", v)) => holder = Some(v.trim().to_string()),
                Some(("since", v)) => since = v.trim().parse().ok(),
                _ => {}
            }
        }
        Some(Self {
            pid: pid?,
            holder: holder?,
            since: since?,
        })
    }

    /// Stale: too old, or its process is gone (same machine, Linux).
    fn stale(&self, holder: &str, now: i64, stale_after: Duration) -> bool {
        if now - self.since > stale_after.as_secs() as i64 {
            return true;
        }
        self.holder == holder
            && Path::new("/proc/self").exists()
            && !Path::new(&format!("/proc/{}", self.pid)).exists()
    }
}

impl EarthLock {
    /// Takes the lock of the earth folder `dir` for `holder` (the machine
    /// label), waiting up to `wait` for a merge that holds it.
    pub fn acquire(
        dir: &Path,
        holder: &str,
        wait: Duration,
        stale_after: Duration,
    ) -> Result<Self, String> {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let path = dir.join(LOCK_FILE);
        let me = LockInfo {
            pid: std::process::id(),
            holder: holder.to_string(),
            since: now_unix(),
        };
        let t0 = Instant::now();
        loop {
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(mut f) => {
                    use std::io::Write;
                    f.write_all(me.text().as_bytes())
                        .map_err(|e| format!("{}: {e}", path.display()))?;
                    return Ok(Self { path });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(format!("{}: {e}", path.display())),
            }
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            let info = LockInfo::parse(&text);
            let stale = match &info {
                Some(i) => i.stale(holder, now_unix(), stale_after),
                // Unreadable: being written this instant, or damaged –
                // stale once its file is older than the stale age.
                None => std::fs::metadata(&path)
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|m| m.elapsed().ok())
                    .is_some_and(|age| age > stale_after),
            };
            if stale {
                Self::clear_stale(&path, &text);
                eprintln!(
                    "earth: cleared a stale lock ({})",
                    text.replace('\n', " ").trim()
                );
                continue;
            }
            if t0.elapsed() >= wait {
                let who = info.map_or("an unreadable lock".to_string(), |i| {
                    format!(
                        "pid {} on {} since {} s",
                        i.pid,
                        i.holder,
                        now_unix() - i.since
                    )
                });
                return Err(format!(
                    "the earth folder {} is locked by another merge ({who}); try again later or give --wait SECONDS",
                    dir.display()
                ));
            }
            std::thread::sleep(Duration::from_millis(500).min(wait.saturating_sub(t0.elapsed())));
        }
    }

    /// Moves a stale lock away; if what was moved is not the lock judged
    /// stale (another merge cleared it and took the lock meanwhile), puts
    /// it back unless a new lock exists.
    fn clear_stale(path: &Path, seen: &str) {
        let aside = path.with_extension(format!("stale.{}", std::process::id()));
        if std::fs::rename(path, &aside).is_err() {
            return;
        }
        let moved = std::fs::read_to_string(&aside).unwrap_or_default();
        if moved != seen {
            let _ = std::fs::hard_link(&aside, path);
        }
        let _ = std::fs::remove_file(&aside);
    }
}

impl Drop for EarthLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Refuses to merge anywhere but on marge (see the module docs).
pub fn check_signer_machine(anywhere: bool) -> Result<String, String> {
    let label = std::env::var(SIGNER_ENV).unwrap_or_default();
    if label == SIGNER_MACHINE {
        return Ok(label);
    }
    if anywhere {
        return Ok(if label.is_empty() {
            "local".into()
        } else {
            label
        });
    }
    Err(format!(
        "the earth root is merged and signed on {SIGNER_MACHINE} only (scripts/earth-merge.sh runs it there with {SIGNER_ENV}={SIGNER_MACHINE}); --anywhere for tests and trial folders"
    ))
}

/// What `earth merge` takes.
pub struct MergeOpts<'a> {
    pub earth: &'a Path,
    pub region: &'a Path,
    pub name: &'a str,
    pub key: Option<&'a SigningKeyPair>,
    pub contracts: Option<&'a Path>,
    pub osm: String,
    pub dem: String,
    pub keep_manifests: bool,
    pub objects: bool,
    pub wait: Duration,
    pub stale_after: Duration,
    pub anywhere: bool,
}

/// A region's signed version folder, read and checked as `RegionSquares`.
fn read_region(dir: &Path, name: &str) -> Result<RegionSquares, String> {
    let p = dir.join(root::ROOT_FILE);
    let bytes = std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    let opened = root::open_root(
        &bytes,
        &TrustStore::default(),
        now_unix(),
        UnsignedPolicy::Warn,
    )
    .map_err(|e| format!("{}: {e}", p.display()))?;
    let mut manifests = Vec::with_capacity(opened.root.manifests.len());
    for r in &opened.root.manifests {
        let mp = dir.join(&r.path);
        let b = std::fs::read(&mp).map_err(|e| format!("{}: {e}", mp.display()))?;
        let m = opened.manifest(r, &b)?;
        manifests.push((m, b));
    }
    if manifests.is_empty() {
        return Err(format!("{}: the root lists no square", p.display()));
    }
    let r = &opened.root;
    Ok(RegionSquares {
        name: name.to_string(),
        title: r.zones.first().map(|z| z.name.clone()).unwrap_or_default(),
        routes: r.zones.iter().flat_map(|z| z.routes.clone()).collect(),
        version: r.version.clone(),
        root_sha256: opened.sha256,
        source: r.source.clone(),
        manifests,
        names: r.names.clone(),
        licences: r
            .lod
            .as_ref()
            .map(|l| l.licences.clone())
            .unwrap_or_default(),
        border: Vec::new(),
        built: None,
        enrich: true,
    })
}

/// Every block's border contracts under `dir` (`DIR/<zone>/*.contracts`).
fn read_contracts(dir: &Path) -> Result<Vec<earth::BorderVertex>, String> {
    let mut files = Vec::new();
    let rd = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for z in rd.filter_map(Result::ok).map(|e| e.path()) {
        if !z.is_dir() {
            continue;
        }
        let inner = std::fs::read_dir(&z).map_err(|e| format!("{}: {e}", z.display()))?;
        files.extend(
            inner
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == "contracts")),
        );
    }
    files.sort();
    let mut out = Vec::new();
    for f in files {
        let t = std::fs::read_to_string(&f).map_err(|e| format!("{}: {e}", f.display()))?;
        out.extend(earth::parse_contracts(&t).map_err(|e| format!("{}: {e}", f.display()))?);
    }
    Ok(out)
}

/// Writes `bytes` to `path` through a temporary file (readers never see
/// half a file).
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    std::fs::write(&tmp, bytes).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
}

/// Stores the files the region's manifests list, and its name files (its
/// root lists them; the merge moves them into the square manifests), in `earth/objects/` by
/// content (a hard link where the file system allows, else a copy), each
/// checked by its size and SHA-256 first. Returns (stored, already there,
/// bytes stored).
fn store_objects(
    earth_dir: &Path,
    region_dir: &Path,
    manifests: &[BlockManifest],
    names: &[root::NamesRef],
) -> Result<(usize, usize, u64), String> {
    let (mut stored, mut had, mut bytes) = (0, 0, 0u64);
    let mut seen = std::collections::BTreeSet::new();
    let named = names
        .iter()
        .map(|n| ((n.path.as_str(), n.size, n.sha256), n.square.as_str()));
    let listed = manifests
        .iter()
        .flat_map(|m| m.files().map(|f| (f, m.square.as_str())));
    for ((path, size, sha), square) in listed.chain(named) {
        if !seen.insert(sha) {
            continue;
        }
        let dest = earth_dir.join(earth::object_path(&sha));
        if dest.is_file() {
            had += 1;
            continue;
        }
        let src = region_dir.join(path);
        let data = std::fs::read(&src).map_err(|e| format!("{}: {e}", src.display()))?;
        if data.len() as u64 != size || sha256(&data) != sha {
            return Err(format!(
                "{}: does not match its size and SHA-256 in square {}",
                src.display(),
                square
            ));
        }
        if let Some(d) = dest.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        let tmp = dest.with_extension(format!("tmp.{}", std::process::id()));
        let _ = std::fs::remove_file(&tmp);
        if std::fs::hard_link(&src, &tmp).is_err() {
            std::fs::write(&tmp, &data).map_err(|e| format!("{}: {e}", tmp.display()))?;
        }
        std::fs::rename(&tmp, &dest).map_err(|e| format!("{}: {e}", dest.display()))?;
        stored += 1;
        bytes += size;
    }
    Ok((stored, had, bytes))
}

/// The earth root in `dir`, if there is one (checked; a root by a key not
/// in the default trust store is read with a warning – the publisher's
/// own folder –, a damaged one refused).
fn read_earth(dir: &Path) -> Result<Option<earth::OpenedEarth>, String> {
    let p = dir.join(EARTH_ROOT_FILE);
    if !p.exists() {
        return Ok(None);
    }
    let bytes = std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    earth::open_earth(
        &bytes,
        &TrustStore::default(),
        now_unix(),
        UnsignedPolicy::Warn,
    )
    .map(Some)
    .map_err(|e| format!("{}: {e}", p.display()))
}

/// `world-builder earth merge`.
pub fn merge(o: &MergeOpts) -> Result<(), String> {
    let t0 = Instant::now();
    let holder = check_signer_machine(o.anywhere)?;
    if o.key.is_none() && !o.anywhere {
        return Err("--key is needed (an unsigned earth root only with --anywhere)".into());
    }
    let mut region = read_region(o.region, o.name)?;
    region.enrich = !o.keep_manifests;
    if let Some(c) = o.contracts {
        region.border = read_contracts(c)?;
    }
    region.built = Some(BuiltStamp {
        osm: o.osm.clone(),
        dem: o.dem.clone(),
        builder: env!("CARGO_PKG_VERSION").to_string(),
        region: region.name.clone(),
        region_version: region.version.clone(),
    });
    let _lock = EarthLock::acquire(o.earth, &holder, o.wait, o.stale_after)?;
    let prev = read_earth(o.earth)?;
    let earth_dir = o.earth.to_path_buf();
    let mut read = |p: &str| {
        let f = earth_dir.join(p);
        std::fs::read(&f).map_err(|e| format!("{}: {e}", f.display()))
    };
    let created = now_unix();
    let out = earth::merge(
        prev.as_ref().map(|e| (&e.root, e.sha256)),
        &mut read,
        &region,
        created,
    )?;
    if !out.changed {
        println!(
            "earth: nothing to merge – version {} already holds region {} version {} ({} squares, unchanged); nothing signed",
            prev.as_ref().map_or("-", |e| e.root.version.as_str()),
            region.name,
            region.version,
            out.squares_kept.len()
        );
        return Ok(());
    }
    let manifests: Vec<BlockManifest> = region.manifests.iter().map(|(m, _)| m.clone()).collect();
    let (stored, had, stored_bytes) = if o.objects {
        store_objects(o.earth, o.region, &manifests, &region.names)?
    } else {
        (0, 0, 0)
    };
    let mut written_bytes = 0u64;
    for (path, b) in &out.files {
        let p = o.earth.join(path);
        if !p.is_file() {
            write_atomic(&p, b)?;
            written_bytes += b.len() as u64;
        }
    }
    let json = match o.key {
        Some(k) => earth::to_signed_json(&out.root, k),
        None => {
            eprintln!("warning: no --key: the earth root is UNSIGNED (a trial folder)");
            earth::to_unsigned_json(&out.root)
        }
    };
    let v = &out.root.version;
    write_atomic(
        &o.earth.join(VERSIONS_DIR).join(format!("{v}.json")),
        json.as_bytes(),
    )?;
    write_atomic(&o.earth.join(EARTH_ROOT_FILE), json.as_bytes())?;
    write_atomic(
        &o.earth.join(EARTH_LATEST_FILE),
        format!("{v}\n").as_bytes(),
    )?;
    println!(
        "earth: region {} version {} merged into earth version {v}{}: {} square manifest(s) written, {} unchanged; super-square(s) written: {} ({} kept); {} border vertices{}; {:.1} kB of manifests; objects: {stored} stored ({:.1} MB), {had} already there; root.json {:.1} kB, {}, SHA-256 {}; {:.0} ms{}",
        region.name,
        region.version,
        prev.as_ref()
            .map_or(String::new(), |e| format!(" (from {})", e.root.version)),
        out.squares_written.len(),
        out.squares_kept.len(),
        if out.supers_written.is_empty() {
            "none".to_string()
        } else {
            out.supers_written.join(", ")
        },
        out.supers_kept,
        region.border.len() - out.border_unplaced,
        if out.border_unplaced > 0 {
            format!(
                " ({} outside the region's squares, left out)",
                out.border_unplaced
            )
        } else {
            String::new()
        },
        written_bytes as f64 / 1e3,
        stored_bytes as f64 / 1e6,
        json.len() as f64 / 1e3,
        if o.key.is_some() {
            "signed"
        } else {
            "UNSIGNED"
        },
        sha256(json.as_bytes()),
        t0.elapsed().as_secs_f64() * 1000.0,
        peak_memory_mb().map_or(String::new(), |m| format!(", {m:.0} MB of memory at most"))
    );
    Ok(())
}

/// What `earth verify` found.
#[derive(Debug, Default, PartialEq)]
pub struct VerifyReport {
    pub version: String,
    pub supers: usize,
    pub squares: usize,
    pub objects_checked: usize,
}

/// `world-builder earth verify`: the root's signature (against `trust`;
/// `allow_unsigned`: intact is enough), every super-square and square
/// manifest by size and SHA-256, and with `objects` every listed file in
/// `objects/` by size and SHA-256.
pub fn verify(
    dir: &Path,
    trust: &TrustStore,
    allow_unsigned: bool,
    objects: bool,
) -> Result<VerifyReport, String> {
    let p = dir.join(EARTH_ROOT_FILE);
    let bytes = std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    let policy = if allow_unsigned {
        UnsignedPolicy::Warn
    } else {
        UnsignedPolicy::Refuse
    };
    let opened = earth::open_earth(&bytes, trust, now_unix(), policy)
        .map_err(|e| format!("{}: {e}", p.display()))?;
    if let TrustStatus::Untrusted(why) = &opened.trust {
        eprintln!("warning: {}: {why}", p.display());
    }
    let mut rep = VerifyReport {
        version: opened.root.version.clone(),
        ..VerifyReport::default()
    };
    for s in &opened.root.supers {
        let f = dir.join(&s.path);
        let b = std::fs::read(&f).map_err(|e| format!("{}: {e}", f.display()))?;
        let sup = opened.super_square(s, &b)?;
        rep.supers += 1;
        for r in &sup.squares {
            let f = dir.join(&r.path);
            let b = std::fs::read(&f).map_err(|e| format!("{}: {e}", f.display()))?;
            let m = opened.manifest(r, &b)?;
            rep.squares += 1;
            if objects {
                for (path, size, sha) in m.files() {
                    let f = dir.join(earth::object_path(&sha));
                    let d =
                        std::fs::read(&f).map_err(|e| format!("{path} ({}): {e}", f.display()))?;
                    if d.len() as u64 != size || sha256(&d) != sha {
                        return Err(format!(
                            "{path} ({}): does not match its SHA-256",
                            f.display()
                        ));
                    }
                    rep.objects_checked += 1;
                }
            }
        }
    }
    println!(
        "earth version {} (root SHA-256 {}): {} super-square(s), {} square manifest(s){} – intact{}",
        rep.version,
        opened.sha256,
        rep.supers,
        rep.squares,
        if objects {
            format!(", {} files", rep.objects_checked)
        } else {
            String::new()
        },
        match &opened.trust {
            TrustStatus::Trusted(_) => ", signed by a trusted key",
            _ => ", NOT signed by a trusted key",
        }
    );
    Ok(rep)
}

/// A region's files compared with the earth's (`earth verify --against`).
#[derive(Debug, Default, Clone, PartialEq)]
pub struct RegionCheck {
    pub region: String,
    pub version: String,
    pub blocks: usize,
    pub tiles: usize,
    pub names: usize,
    pub routes: usize,
    pub far_tiles: usize,
    /// Far tiles the earth has from another region (the same place from
    /// that region's land, or its build of the elevation model).
    pub far_from_others: usize,
    /// Bytes of the region's files.
    pub bytes: u64,
}

/// The earth against the region versions it was merged from (spec 4.7.5
/// *E4e – built*): every graph block, level-0 tile, name file and route of
/// each region is in the earth, the same file (size and SHA-256), once; the
/// earth has none of its own; every far tile is there, one of a region that
/// drew it from its land never as another's from the elevation model alone.
/// Every difference is listed in the error.
pub fn verify_against(
    dir: &Path,
    trust: &TrustStore,
    allow_unsigned: bool,
    regions: &[PathBuf],
) -> Result<Vec<RegionCheck>, String> {
    use std::collections::{BTreeMap, BTreeSet};
    let policy = if allow_unsigned {
        UnsignedPolicy::Warn
    } else {
        UnsignedPolicy::Refuse
    };
    let read = |p: &str| {
        let f = dir.join(p);
        std::fs::read(&f).map_err(|e| format!("{}: {e}", f.display()))
    };
    let opened = earth::open_earth(&read(EARTH_ROOT_FILE)?, trust, now_unix(), policy)
        .map_err(|e| e.to_string())?;
    let mut wrong: Vec<String> = Vec::new();
    // The earth's files by name: "block NAME", "tile NAME", "names SQ LEVEL".
    let mut have: BTreeMap<String, (u64, ocw_world::manifest::Sha256Hash)> = BTreeMap::new();
    let mut far = BTreeMap::new();
    let mut objects: BTreeMap<ocw_world::manifest::Sha256Hash, u64> = BTreeMap::new();
    for s in &opened.root.supers {
        for r in &opened.super_square(s, &read(&s.path)?)?.squares {
            let m = opened.manifest(r, &read(&r.path)?)?;
            for (_, size, sha) in m.files() {
                objects.insert(sha, size);
            }
            let files = (m.blocks.iter())
                .map(|b| (format!("block {}", b.name), (b.size, b.sha256)))
                .chain((m.tiles.iter()).map(|t| (format!("tile {}", t.name), (t.size, t.sha256))))
                .chain((m.names.iter()).map(|n| {
                    (
                        format!("names {} {}", n.square, n.level),
                        (n.size, n.sha256),
                    )
                }));
            for (k, v) in files {
                if have.insert(k.clone(), v).is_some() {
                    wrong.push(format!("{k}: twice in the earth"));
                }
            }
            for l in m.lod {
                if let Some(old) = far.insert(l.name.clone(), l) {
                    wrong.push(format!("far tile {}: twice in the earth", old.name));
                }
            }
        }
    }
    let mut known = BTreeSet::new();
    let mut known_far = BTreeMap::<String, Vec<_>>::new();
    let mut out = Vec::new();
    let mut read_regions = Vec::new();
    for p in regions {
        let r = read_region(p, "region")?;
        for (m, _) in &r.manifests {
            for l in &m.lod {
                known_far
                    .entry(l.name.clone())
                    .or_default()
                    .push((l.sha256, l.from.starts_with("level0")));
            }
        }
        read_regions.push(r);
    }
    for r in &read_regions {
        let Some(entry) = (opened.root.regions.iter())
            .find(|e| e.root_sha256 == r.root_sha256 && e.version == r.version)
        else {
            wrong.push(format!(
                "region version {}: not in the earth root",
                r.version
            ));
            continue;
        };
        let mut c = RegionCheck {
            region: entry.name.clone(),
            version: r.version.clone(),
            routes: r.routes.len(),
            names: r.names.len(),
            ..RegionCheck::default()
        };
        let mut want = Vec::new();
        for (m, _) in &r.manifests {
            c.blocks += m.blocks.len();
            c.tiles += m.tiles.len();
            c.far_tiles += m.lod.len();
            c.bytes += m.files().map(|(_, size, _)| size).sum::<u64>();
            for b in &m.blocks {
                want.push((format!("block {}", b.name), (b.size, b.sha256)));
            }
            for t in &m.tiles {
                want.push((format!("tile {}", t.name), (t.size, t.sha256)));
            }
            for l in &m.lod {
                match far.get(&l.name) {
                    None => wrong.push(format!("far tile {} of {}: missing", l.name, c.region)),
                    Some(e) if e.sha256 == l.sha256 => {}
                    Some(e) => {
                        c.far_from_others += 1;
                        let of = &known_far[&l.name];
                        if !of.iter().any(|(sha, _)| *sha == e.sha256) {
                            wrong.push(format!("far tile {}: of none of the regions", l.name));
                        }
                        if l.from.starts_with("level0") && !e.from.starts_with("level0") {
                            wrong.push(format!(
                                "far tile {} of {}: drawn from its land, the earth has one from the elevation model",
                                l.name, c.region
                            ));
                        }
                    }
                }
            }
        }
        for n in &r.names {
            c.bytes += n.size;
            want.push((
                format!("names {} {}", n.square, n.level),
                (n.size, n.sha256),
            ));
        }
        for (k, v) in want {
            match have.get(&k) {
                None => wrong.push(format!("{k} of {}: missing", c.region)),
                Some(e) if *e != v => wrong.push(format!("{k} of {}: another file", c.region)),
                Some(_) => {}
            }
            known.insert(k);
        }
        if entry.routes != r.routes {
            wrong.push(format!("the routes of {} differ", c.region));
        }
        for x in &entry.routes {
            if !have.contains_key(&format!("block {}", x.start_block)) {
                wrong.push(format!("route {:?}: its block is missing", x.name));
            }
        }
        out.push(c);
    }
    wrong.extend(
        (have.keys())
            .filter(|k| !known.contains(*k))
            .map(|k| format!("{k}: in none of the regions")),
    );
    wrong.extend(
        (far.keys())
            .filter(|k| !known_far.contains_key(*k))
            .map(|k| format!("far tile {k}: in none of the regions")),
    );
    for c in &out {
        println!(
            "  {} ({}): {} blocks, {} tiles, {} name files, {} route(s), {} far tiles ({} from another region), {:.1} MB",
            c.region,
            c.version,
            c.blocks,
            c.tiles,
            c.names,
            c.routes,
            c.far_tiles,
            c.far_from_others,
            c.bytes as f64 / 1e6
        );
    }
    let (all, once) = (
        out.iter().map(|c| c.bytes).sum::<u64>(),
        objects.values().sum::<u64>(),
    );
    println!(
        "  the regions together {:.1} MB, the earth's {} files {:.1} MB ({:.1} MB the same file more than once or taken from another region)",
        all as f64 / 1e6,
        objects.len(),
        once as f64 / 1e6,
        (all as f64 - once as f64) / 1e6
    );
    if !wrong.is_empty() {
        return Err(format!(
            "{} difference(s) between the earth and its regions:\n  {}",
            wrong.len(),
            wrong
                .iter()
                .take(40)
                .cloned()
                .collect::<Vec<_>>()
                .join("\n  ")
        ));
    }
    println!(
        "earth against {} region(s): nothing lost, nothing doubled",
        out.len()
    );
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_world::grid::files::BlockEntry;
    use ocw_world::grid::root::{RootManifest, Square};
    use ocw_world::manifest::RootKeyPair;

    fn key() -> (RootKeyPair, SigningKeyPair) {
        let rk = RootKeyPair::from_seed("Fictional earth root", [51; 32]);
        let s = [52; 32];
        let now = now_unix();
        let cert = rk.certify(
            "fictional earth signing",
            SigningKeyPair::public_key_of(s),
            now - 1000,
            now + 100_000,
        );
        (rk, SigningKeyPair::new(s, cert).unwrap())
    }

    /// A region's version folder on disk: one square, `blocks` 8 km graph
    /// blocks with made-up content, an unsigned root.
    fn region_dir(dir: &Path, zone: &str, e: i32, n: i32, blocks: &[(i32, i32)], tag: &str) {
        let sq = Square::containing(ocw_world::geo::UtmZone::parse(zone).unwrap(), e, n);
        let mut m = BlockManifest::empty(&sq);
        for &(be, bn) in blocks {
            let name = format!("{zone}/{be}/{bn}/8");
            let path = format!("blocks/{zone}/{be}_{bn}_8.ocwblock");
            let data = format!("made-up block {name} {tag}").into_bytes();
            let p = dir.join(&path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, &data).unwrap();
            m.blocks.push(BlockEntry {
                name,
                path,
                size: data.len() as u64,
                sha256: sha256(&data),
                tiles: 64,
            });
        }
        m.set_min_app();
        let b = m.to_bytes();
        let path = format!("manifests/{}.json", sha256(&b));
        std::fs::create_dir_all(dir.join("manifests")).unwrap();
        std::fs::write(dir.join(&path), &b).unwrap();
        let r = RootManifest {
            format: root::ROOT_FORMAT,
            min_app: None,
            version: format!("{tag}-v1"),
            created_unix_s: now_unix() - 10,
            source: format!("Fictional {tag}"),
            zones: Vec::new(),
            manifests: vec![m.reference(path, &b)],
            lod: None,
            names: Vec::new(),
        };
        std::fs::write(dir.join(root::ROOT_FILE), root::to_unsigned_json(&r)).unwrap();
    }

    fn opts<'a>(
        earth: &'a Path,
        region: &'a Path,
        name: &'a str,
        k: &'a SigningKeyPair,
    ) -> MergeOpts<'a> {
        MergeOpts {
            earth,
            region,
            name,
            key: Some(k),
            contracts: None,
            osm: "2026-12-14".into(),
            dem: "Fictional DEM".into(),
            keep_manifests: false,
            objects: true,
            wait: Duration::ZERO,
            stale_after: Duration::from_secs(7200),
            anywhere: true,
        }
    }

    #[test]
    fn regions_merge_into_an_earth_folder_that_verifies() {
        let tmp = tempfile::tempdir().unwrap();
        let (a, b, e) = (
            tmp.path().join("a"),
            tmp.path().join("b"),
            tmp.path().join("earth"),
        );
        region_dir(&a, "32N", 448, 5376, &[(448, 5376)], "north");
        region_dir(&b, "32N", 512, 5376, &[(512, 5376)], "east");
        let (rk, k) = key();
        merge(&opts(&e, &a, "fictional-north", &k)).unwrap();
        let trust = TrustStore::new([rk.public()]);
        let first = verify(&e, &trust, false, true).unwrap();
        assert_eq!(
            (first.supers, first.squares, first.objects_checked),
            (1, 1, 1)
        );
        let a_manifests: Vec<_> = std::fs::read_dir(e.join("manifests"))
            .unwrap()
            .map(|x| x.unwrap().file_name())
            .collect();
        merge(&opts(&e, &b, "fictional-east", &k)).unwrap();
        let second = verify(&e, &trust, false, true).unwrap();
        assert_eq!(
            (second.supers, second.squares, second.objects_checked),
            (1, 2, 2)
        );
        assert!(second.version > first.version);
        // A's manifest file is still there, unchanged (same name = hash).
        for f in &a_manifests {
            assert!(e.join("manifests").join(f).is_file());
        }
        // Both versions are kept for pins; latest names the second.
        assert!(
            e.join(VERSIONS_DIR)
                .join(format!("{}.json", first.version))
                .is_file()
        );
        let latest = std::fs::read_to_string(e.join(EARTH_LATEST_FILE)).unwrap();
        assert_eq!(latest.trim(), second.version);
        // The lock is gone after the merge.
        assert!(!e.join(LOCK_FILE).exists());
        // A damaged object fails the deep check.
        let o = std::fs::read_dir(e.join("objects"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let f = std::fs::read_dir(&o)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        std::fs::remove_file(&f).unwrap();
        std::fs::write(&f, b"changed").unwrap();
        assert!(verify(&e, &trust, false, true).is_err());
        assert!(verify(&e, &trust, false, false).is_ok());
        // The region folders are not changed by the merge (hard links are
        // replaced, not written through): A's block reads as before.
        let blk = std::fs::read(a.join("blocks/32N/448_5376_8.ocwblock")).unwrap();
        assert!(blk.starts_with(b"made-up block"));
    }

    /// Spec 4.7.5 *E4e – built*: four made-up regions, two of them in one
    /// zone whose far views reach into each other, in one earth: every
    /// file of each – its name files too, which only its root lists – is
    /// stored, and the comparison with the regions finds nothing lost and
    /// nothing doubled; a region merged from elsewhere, or a block the
    /// earth lost, is found.
    #[test]
    fn four_regions_in_one_earth_lose_and_double_nothing() {
        use ocw_world::lod::index::LodEntry;
        let tmp = tempfile::tempdir().unwrap();
        let e = tmp.path().join("earth");
        let (rk, k) = key();
        let trust = TrustStore::new([rk.public()]);
        let file = |dir: &Path, path: &str, text: String| {
            let p = dir.join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, &text).unwrap();
            (text.len() as u64, sha256(text.as_bytes()))
        };
        // Adds a far tile at 32N 448, 5312 and a name file to a region.
        let add = |dir: &Path, tag: &str, from: &str, blocks_sq: &str| {
            let p = dir.join(root::ROOT_FILE);
            let o = root::open_root(
                &std::fs::read(&p).unwrap(),
                &TrustStore::default(),
                now_unix(),
                UnsignedPolicy::Warn,
            )
            .unwrap();
            let mut r = o.root;
            let sq = Square::parse("32N/448/5312/64").unwrap();
            let mut m = (r.manifests.iter())
                .find(|x| x.square == sq.name())
                .map(|x| {
                    serde_json::from_slice(&std::fs::read(dir.join(&x.path)).unwrap()).unwrap()
                })
                .unwrap_or_else(|| BlockManifest::empty(&sq));
            let (size, sha) = file(dir, "lod/L2/32N/448_5312.ocwlod", format!("far {tag}"));
            m.lod.push(LodEntry {
                name: "L2/32N/448/5312".into(),
                path: "lod/L2/32N/448_5312.ocwlod".into(),
                size,
                sha256: sha,
                from: from.into(),
                sea: false,
            });
            let b = m.to_bytes();
            let mp = format!("manifests/{}.json", sha256(&b));
            std::fs::write(dir.join(&mp), &b).unwrap();
            r.manifests.retain(|x| x.square != sq.name());
            r.manifests.push(m.reference(mp, &b));
            let np = "names/a.0.ocwnames";
            let (size, sha) = file(dir, np, format!("names {tag}"));
            r.names.push(root::NamesRef {
                square: blocks_sq.into(),
                level: 0,
                path: np.into(),
                size,
                sha256: sha,
                places: 1,
                roads: 0,
            });
            std::fs::write(&p, root::to_unsigned_json(&r)).unwrap();
        };
        let dirs: Vec<PathBuf> = ["north", "south", "west", "island"]
            .iter()
            .map(|n| tmp.path().join(n))
            .collect();
        region_dir(&dirs[0], "32N", 448, 5312, &[(448, 5312)], "north");
        region_dir(&dirs[1], "32N", 512, 5184, &[(536, 5216)], "south");
        region_dir(&dirs[2], "31N", 320, 4672, &[(376, 4704)], "west");
        region_dir(&dirs[3], "28N", 320, 3136, &[(344, 3136)], "island");
        add(&dirs[0], "north", "level0+dem", "32N/448/5312/64");
        add(&dirs[1], "south", "dem", "32N/512/5184/64");
        for (d, n) in dirs.iter().zip(["north", "south", "west", "island"]) {
            merge(&opts(&e, d, n, &k)).unwrap();
        }
        let v = verify(&e, &trust, false, true).unwrap();
        // Four blocks, two name files, one far tile.
        assert_eq!((v.supers, v.squares, v.objects_checked), (4, 4, 7));
        let c = verify_against(&e, &trust, false, &dirs).unwrap();
        assert_eq!(c.iter().map(|c| c.blocks).sum::<usize>(), 4);
        assert_eq!((c[0].far_from_others, c[1].far_from_others), (0, 1));
        // A region left out: its files are nobody's.
        let err = verify_against(&e, &trust, false, &dirs[..3]).unwrap_err();
        assert!(err.contains("block 28N/344/3136/8: in none"), "{err}");
        // Another build of a region than the one merged.
        let other = tmp.path().join("other");
        region_dir(&other, "28N", 320, 3136, &[(344, 3136)], "other");
        let err = verify_against(&e, &trust, false, &[other]).unwrap_err();
        assert!(err.contains("not in the earth root"), "{err}");
    }

    #[test]
    fn the_lock_blocks_a_second_merge_and_a_stale_lock_is_cleared() {
        let tmp = tempfile::tempdir().unwrap();
        let e = tmp.path().join("earth");
        let hour = Duration::from_secs(3600);
        let held = EarthLock::acquire(&e, "marge", Duration::ZERO, hour).unwrap();
        let err = EarthLock::acquire(&e, "marge", Duration::from_millis(600), hour).unwrap_err();
        assert!(err.contains("locked by another merge"), "{err}");
        assert!(
            err.contains(&format!("pid {}", std::process::id())),
            "{err}"
        );
        // A merge into a locked folder fails the same way, writing nothing.
        let a = tmp.path().join("a");
        region_dir(&a, "32N", 448, 5376, &[(448, 5376)], "north");
        let (_, k) = key();
        let err = merge(&MergeOpts {
            stale_after: hour,
            ..opts(&e, &a, "fictional-north", &k)
        })
        .unwrap_err();
        assert!(err.contains("locked"), "{err}");
        assert!(!e.join(EARTH_ROOT_FILE).exists());
        drop(held);
        assert!(!e.join(LOCK_FILE).exists());
        // Too old: cleared.
        std::fs::write(
            e.join(LOCK_FILE),
            LockInfo {
                pid: std::process::id(),
                holder: "marge".into(),
                since: now_unix() - 7200,
            }
            .text(),
        )
        .unwrap();
        let l = EarthLock::acquire(&e, "marge", Duration::ZERO, hour).unwrap();
        drop(l);
        // Its process gone (same machine): cleared; on another machine's
        // label it is kept until it is old.
        if Path::new("/proc/self").exists() {
            let dead = LockInfo {
                pid: 0x3fff_fff0,
                holder: "marge".into(),
                since: now_unix(),
            };
            std::fs::write(e.join(LOCK_FILE), dead.text()).unwrap();
            assert!(EarthLock::acquire(&e, "leela", Duration::ZERO, hour).is_err());
            let l = EarthLock::acquire(&e, "marge", Duration::ZERO, hour).unwrap();
            drop(l);
        }
    }

    #[test]
    fn the_merge_refuses_other_machines_without_the_test_flag() {
        // SIGNER_ENV is not set in test runs.
        if std::env::var(SIGNER_ENV).is_err() {
            assert!(
                check_signer_machine(false)
                    .unwrap_err()
                    .contains("marge only")
            );
            assert_eq!(check_signer_machine(true).unwrap(), "local");
        }
    }

    #[test]
    fn the_worldgen_contract_files_parse_as_border_vertices() {
        use ocw_worldgen::road_blocks::{Contract, ContractBook, Lines};
        let frame = ocw_world::geo::UtmFrame {
            zone: ocw_world::geo::UtmZone::parse("32N").unwrap(),
            easting0: 448_000.0,
            northing0: 5_440_000.0,
        };
        let lines = Lines::of_frame(&frame);
        let block = lines.block_of([9000.0, 60_000.0]);
        let mut book = ContractBook::default();
        book.by_key.insert(
            0xab,
            Contract {
                key: 0xab,
                at: [456_000.0, 5_380_123.456],
                height: 512.345,
                grade: Some(-0.012),
                set_by: block,
            },
        );
        let text = book.block_text(&lines, block);
        let v = earth::parse_contracts(&text).unwrap();
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].block, lines.name(block));
        assert_eq!(v[0].key, "00000000000000ab");
        assert_eq!(
            (v[0].e_mm, v[0].n_mm, v[0].h_mm),
            (456_000_000, 5_380_123_456, 512_345)
        );
        assert_eq!(v[0].grade_e6, Some(-12_000));
    }
}
