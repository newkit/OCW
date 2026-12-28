//! What an uninstall may delete, and how (spec 11.7 Q8, v-next).
//!
//! **The rules, because this deletes a rider's files:**
//!
//! - Only the entries of [`ENTRIES`] are ever deleted: fixed names below
//!   three folders the system names (the home folder, roaming and local
//!   application data). No path comes from the command line, from the
//!   environment, from `ocw.toml` or from the pointer file `location`; a
//!   rider who keeps the OCW folder elsewhere is told where it is, and it
//!   stays.
//! - A system folder that is empty, relative, a drive's root or directly
//!   below one ([`check_base`]) deletes nothing at all.
//! - No link or junction is followed: an entry that is one, or that lies
//!   behind one, stays ([`Refusal::Link`]); a link inside a deleted folder
//!   is removed itself, what it points to stays.
//! - Of the downloaded worlds only what the apps downloaded goes: the caches
//!   ([`CACHES`]) and, in a world's folder, the files its manifest lists,
//!   while they are byte for byte what was downloaded. OCW Studio saves
//!   patches, routes and built packages beside the world that is open: those
//!   are the kind *routes*, and any other file there stays.
//! - An unknown kind deletes nothing ([`parse_kinds`]); an upgrade or a
//!   repair never gets here (the installer's condition) and is refused once
//!   more by the program (`--upgrading`).

use std::io;
use std::path::{Component, Path, PathBuf};

use sha2::{Digest, Sha256};

/// The kinds of data the page has a checkbox for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// Rides, photos, profiles, the workshop, the calendar.
    Rides,
    /// Settings, sign-ins and secrets, logs and reports.
    Settings,
    /// Routes, workouts, OCW Studio's projects and autosaves.
    Routes,
    /// Downloaded worlds (they can be downloaded again).
    Worlds,
}

impl Kind {
    pub const ALL: [Kind; 4] = [Kind::Rides, Kind::Settings, Kind::Routes, Kind::Worlds];

    /// Its name in the installer's property `OCWDELETE`.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Rides => "rides",
            Kind::Settings => "settings",
            Kind::Routes => "routes",
            Kind::Worlds => "worlds",
        }
    }

    /// Ticked on the page, and what a silent uninstall deletes.
    pub fn default_on(self) -> bool {
        self == Kind::Worlds
    }
}

/// `none`, or names separated by commas (`worlds,rides`). Anything else is
/// an error: a typing mistake deletes nothing.
pub fn parse_kinds(s: &str) -> Result<Vec<Kind>, String> {
    let s = s.trim();
    if s.is_empty() || s == "none" {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for word in s.split(',').map(str::trim) {
        let kind = Kind::ALL
            .into_iter()
            .find(|k| k.name() == word)
            .ok_or_else(|| format!("unknown kind of data {word:?}: nothing deleted"))?;
        if !out.contains(&kind) {
            out.push(kind);
        }
    }
    out.sort();
    Ok(out)
}

/// The property's value for the ticked kinds.
pub fn kinds_value(kinds: &[Kind]) -> String {
    if kinds.is_empty() {
        return "none".into();
    }
    let names: Vec<_> = kinds.iter().map(|k| k.name()).collect();
    names.join(",")
}

/// The system's folder an entry lies in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Base {
    /// `%USERPROFILE%`
    Home,
    /// `%APPDATA%`
    Roaming,
    /// `%LOCALAPPDATA%`
    Local,
}

/// This user's folders, as the system names them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folders {
    pub home: PathBuf,
    pub roaming: PathBuf,
    pub local: PathBuf,
}

impl Folders {
    pub fn base(&self, b: Base) -> &Path {
        match b {
            Base::Home => &self.home,
            Base::Roaming => &self.roaming,
            Base::Local => &self.local,
        }
    }
}

/// Everything an uninstall may delete: `OCW` in the home folder (spec
/// 3.2.4a), the places before the move to it, and the apps' system folders.
/// The test `the_table_covers_the_apps_folders` holds it against the apps'
/// own list (`ocw_worldstore::home`).
///
/// Not listed, so never deleted: `ocw/location` (where the OCW folder is,
/// if moved), `ocw/keys` (the signing keys of worlds a rider built: they
/// cannot be made again) and whatever else lies there. A file's backups
/// (`NAME.bak`, `NAME.bak.2`, …) go with it. The worlds: [`WORLDS`].
pub const ENTRIES: &[(Kind, Base, &str)] = &[
    (Kind::Rides, Base::Home, "OCW/Activities"),
    (Kind::Rides, Base::Home, "OCW/Profiles"),
    (Kind::Rides, Base::Home, "OCW/Calendar"),
    (Kind::Rides, Base::Home, "Activities/OCW"),
    (Kind::Rides, Base::Roaming, "ocw/rides"),
    (Kind::Rides, Base::Roaming, "ocw/ghosts"),
    (Kind::Rides, Base::Roaming, "ocw/camera-paths"),
    (Kind::Rides, Base::Roaming, "ocw/training"),
    (Kind::Rides, Base::Roaming, "ocw/history"),
    (Kind::Rides, Base::Roaming, "ocw/calendar"),
    (Kind::Rides, Base::Roaming, "ocw/accounts"),
    (Kind::Rides, Base::Roaming, "ocw/photo-thumbs"),
    (Kind::Rides, Base::Roaming, "ocw/photo-index.json"),
    (Kind::Rides, Base::Roaming, "ocw/videos"),
    (Kind::Rides, Base::Roaming, "ocw/workshop.toml"),
    (Kind::Rides, Base::Roaming, "ocw/hearts-ledger.jsonl"),
    (
        Kind::Rides,
        Base::Roaming,
        "ocw/worlds/subscribed-rides.json",
    ),
    (Kind::Settings, Base::Home, "OCW/config"),
    (Kind::Settings, Base::Roaming, "ocw/ocw.toml"),
    (Kind::Settings, Base::Roaming, "ocw/secrets.toml"),
    (Kind::Settings, Base::Roaming, "ocw/settings.toml"),
    (Kind::Settings, Base::Roaming, "ocw/kiosk-settings.toml"),
    (Kind::Settings, Base::Roaming, "ocw/riders.toml"),
    (Kind::Settings, Base::Roaming, "ocw/devices.toml"),
    (Kind::Settings, Base::Roaming, "ocw/joins.txt"),
    (Kind::Settings, Base::Roaming, "ocw/strava.toml"),
    (Kind::Settings, Base::Roaming, "ocw/strava-token.toml"),
    (Kind::Settings, Base::Roaming, "ocw/strava-sync.toml"),
    (Kind::Settings, Base::Roaming, "ocw/strava-manual.toml"),
    (Kind::Settings, Base::Roaming, "ocw/account.json"),
    (Kind::Settings, Base::Roaming, "ocw/trusted-keys.json"),
    (Kind::Settings, Base::Roaming, "ocw/trusted-roots"),
    (Kind::Settings, Base::Roaming, "ocw/fonts"),
    (Kind::Settings, Base::Roaming, "ocw/host-tls"),
    (Kind::Settings, Base::Roaming, "ocw/voice"),
    (Kind::Settings, Base::Roaming, "ocw/server"),
    (Kind::Settings, Base::Roaming, "ocw/perf"),
    (Kind::Settings, Base::Roaming, "ocw/reports"),
    (Kind::Settings, Base::Roaming, "ocw/logs"),
    (Kind::Settings, Base::Local, "OCW/Logs"),
    (Kind::Routes, Base::Home, "OCW/Routes"),
    (Kind::Routes, Base::Home, "OCW/Workouts"),
    (Kind::Routes, Base::Home, "OCW/Studio"),
    (Kind::Routes, Base::Roaming, "ocw/routes"),
    (Kind::Routes, Base::Roaming, "ocw/workouts"),
    (Kind::Routes, Base::Roaming, "ocw/studio"),
];

/// The folders of downloaded worlds (`ocw_worldstore::WorldCache`): never
/// deleted as a whole, see [`downloaded`] and [`studio_work`].
pub const WORLDS: &[(Base, &str)] = &[(Base::Roaming, "ocw/worlds"), (Base::Local, "ocw/worlds")];

/// What the apps keep directly in a folder of [`WORLDS`] beside the worlds
/// themselves: streamed tiles, regions, unfinished downloads, two lists. No
/// app saves a rider's work in them.
pub const CACHES: &[&str] = &[
    "stream",
    "regions",
    ".partial",
    "world-list.json",
    "planned-rides.json",
];
/// The downloaded route library there: its list, and one file per route.
const LIBRARY: &str = "routes";
const LIBRARY_FILES: &[&str] = &["routes.json", "route.gpx"];

const MANIFEST: &str = "manifest.json";
/// OCW Studio's work beside an open world: `X.ocwpatch`, `routes/*.ocwroute`
/// and the packages it built in `patched/`.
const PATCH: &str = "ocwpatch";
const ROUTE: &str = "ocwroute";
const ROUTES: &str = "routes";
const PATCHED: &str = "patched";
/// World ids have at most eight parts, then the version and `routes`.
const DEPTH: usize = 12;

/// The folders that are removed when nothing is left in them.
const PARENTS: &[(Base, &str)] = &[
    (Base::Home, "OCW"),
    (Base::Roaming, "ocw/worlds"),
    (Base::Roaming, "ocw"),
    (Base::Local, "ocw/worlds"),
    (Base::Local, "ocw"),
];

/// Why an entry stays.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The system's folder is no folder of a user.
    Base(PathBuf),
    /// A link or junction on the way.
    Link(PathBuf),
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refusal::Base(p) => write!(f, "{:?} is no user's folder", p.display().to_string()),
            Refusal::Link(p) => write!(f, "{} is a link, it stays", p.display()),
        }
    }
}

/// A user's folder is absolute, has no `..` and lies at least two folders
/// below the drive's root (`C:\Users\ada`). `D:\`, `D:\ada` and an empty
/// path are refused: better nothing deleted than the wrong thing.
pub fn check_base(base: &Path) -> Result<(), Refusal> {
    let bad = || Refusal::Base(base.to_path_buf());
    if !base.is_absolute() {
        return Err(bad());
    }
    let mut normal = 0;
    for c in base.components() {
        match c {
            Component::Normal(_) => normal += 1,
            Component::Prefix(_) | Component::RootDir | Component::CurDir => {}
            Component::ParentDir => return Err(bad()),
        }
    }
    if normal < 2 { Err(bad()) } else { Ok(()) }
}

/// Whether `p` itself is a link: a symbolic link or (Windows) a junction.
/// Never looks through it.
fn is_link(p: &Path) -> io::Result<bool> {
    let m = std::fs::symlink_metadata(p)?;
    #[cfg(windows)]
    {
        // Every kind of reparse point that stands for another place, and,
        // for folders, any reparse point at all (a mounted drive).
        use std::os::windows::fs::MetadataExt;
        const REPARSE_POINT: u32 = 0x400;
        if m.is_dir() && m.file_attributes() & REPARSE_POINT != 0 {
            return Ok(true);
        }
    }
    Ok(m.file_type().is_symlink())
}

/// The path of an entry below its system folder, checked: `Ok(None)` when
/// it is not there.
pub fn locate(folders: &Folders, base: Base, rel: &str) -> Result<Option<PathBuf>, Refusal> {
    let base = folders.base(base);
    check_base(base)?;
    let mut p = base.to_path_buf();
    let mut parts = 0;
    for part in rel.split('/') {
        // The table is ours, but an empty name would mean the system's
        // folder itself.
        if part.is_empty() || part == "." || part == ".." {
            return Err(Refusal::Base(base.to_path_buf()));
        }
        parts += 1;
        p.push(part);
        match is_link(&p) {
            Ok(true) => return Err(Refusal::Link(p)),
            Ok(false) => {}
            Err(_) => return Ok(None),
        }
    }
    debug_assert!(parts >= 2, "{rel}");
    Ok(Some(p))
}

/// Files and bytes below `p` (links count as nothing and are not followed).
pub fn measure(p: &Path) -> (u64, u64) {
    let Ok(m) = std::fs::symlink_metadata(p) else {
        return (0, 0);
    };
    if is_link(p).unwrap_or(true) {
        return (0, 0);
    }
    if !m.is_dir() {
        return (1, m.len());
    }
    let Ok(rd) = std::fs::read_dir(p) else {
        return (0, 0);
    };
    rd.flatten().fold((0, 0), |(n, b), e| {
        let (dn, db) = measure(&e.path());
        (n + dn, b + db)
    })
}

/// What there is of one kind.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Found {
    pub files: u64,
    pub bytes: u64,
    /// The entries that are there.
    pub paths: Vec<PathBuf>,
    /// Those that stay (links).
    pub refused: Vec<Refusal>,
}

/// The names in a folder that are no link, sorted; folders and files apart.
fn listing(dir: &Path) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let (mut dirs, mut files) = (Vec::new(), Vec::new());
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        match is_link(&p) {
            Ok(false) if p.is_dir() => dirs.push(p),
            Ok(false) => files.push(p),
            _ => {}
        }
    }
    dirs.sort();
    files.sort();
    (dirs, files)
}

fn named(p: &Path, name: &str) -> bool {
    p.file_name()
        .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(name))
}

fn has_extension(p: &Path, ext: &str) -> bool {
    p.extension()
        .is_some_and(|e| e.to_string_lossy().eq_ignore_ascii_case(ext))
}

/// The downloaded files of the world in `dir`: those its manifest lists,
/// while size and SHA-256 are the manifest's, and the manifest. Nothing if
/// there is no manifest or it cannot be read.
fn world_files(dir: &Path) -> Vec<PathBuf> {
    let manifest = dir.join(MANIFEST);
    if is_link(&manifest).unwrap_or(true) {
        return Vec::new();
    }
    let Some(json) = std::fs::read(&manifest)
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
    else {
        return Vec::new();
    };
    let Some(files) = json["signed"]["files"].as_array() else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = files
        .iter()
        .filter_map(|f| {
            let name = f["path"].as_str()?;
            // A plain file name, as the apps ask of a manifest.
            if name.is_empty() || name == ".." || name == "." || name.contains(['/', '\\', ':']) {
                return None;
            }
            let p = dir.join(name);
            let same = !is_link(&p).unwrap_or(true)
                && std::fs::metadata(&p)
                    .is_ok_and(|m| m.is_file() && Some(m.len()) == f["size"].as_u64())
                && sha256(&p).ok().as_deref() == f["sha256"].as_str();
            same.then_some(p)
        })
        .collect();
    out.push(manifest);
    out
}

fn sha256(p: &Path) -> io::Result<String> {
    let mut h = Sha256::new();
    io::copy(&mut std::fs::File::open(p)?, &mut h)?;
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// What the apps downloaded into a folder of [`WORLDS`].
fn downloaded(root: &Path) -> Vec<PathBuf> {
    fn worlds(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
        let version = dir
            .file_name()
            .is_some_and(|n| n.to_string_lossy().parse::<u64>().is_ok());
        if version && dir.join(MANIFEST).is_file() {
            out.extend(world_files(dir));
        } else if depth < DEPTH {
            for d in listing(dir).0 {
                worlds(&d, depth + 1, out);
            }
        }
    }
    fn library(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
        let (dirs, files) = listing(dir);
        out.extend(
            files
                .into_iter()
                .filter(|f| LIBRARY_FILES.iter().any(|n| named(f, n))),
        );
        if depth < DEPTH {
            for d in dirs {
                library(&d, depth + 1, out);
            }
        }
    }
    let mut out = Vec::new();
    let (dirs, files) = listing(root);
    for p in files.into_iter().chain(dirs) {
        if CACHES.iter().any(|n| named(&p, n)) {
            out.push(p);
        } else if named(&p, LIBRARY) {
            library(&p, 1, &mut out);
        } else if p.is_dir() {
            worlds(&p, 1, &mut out);
        }
    }
    out
}

/// OCW Studio's work beside the worlds of a folder of [`WORLDS`].
fn studio_work(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    let (dirs, files) = listing(dir);
    let in_routes = named(dir, ROUTES);
    out.extend(
        files
            .into_iter()
            .filter(|f| has_extension(f, PATCH) || (in_routes && has_extension(f, ROUTE))),
    );
    for d in dirs {
        if depth == 0 && CACHES.iter().any(|n| named(&d, n)) {
            continue;
        }
        if named(&d, PATCHED) {
            out.push(d);
        } else if depth < DEPTH {
            studio_work(&d, depth + 1, out);
        }
    }
}

/// A file's backups beside it: `NAME.bak` and `NAME.bak.2`, `.3`, ….
fn backups(file: &Path) -> Vec<PathBuf> {
    let (Some(dir), Some(name)) = (file.parent(), file.file_name()) else {
        return Vec::new();
    };
    let start = format!("{}.bak", name.to_string_lossy().to_lowercase());
    listing(dir)
        .1
        .into_iter()
        .filter(|p| {
            let n = p.file_name().unwrap_or_default().to_string_lossy();
            match n.to_lowercase().strip_prefix(&start) {
                Some("") => true,
                Some(rest) => rest
                    .strip_prefix('.')
                    .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit())),
                None => false,
            }
        })
        .collect()
}

/// Every file and folder that is of `kind`, and what stays although it is
/// named (links). The page shows this list, and it is what is deleted.
fn items(folders: &Folders, kind: Kind) -> (Vec<PathBuf>, Vec<Refusal>) {
    let (mut out, mut refused) = (Vec::new(), Vec::new());
    // All three or nothing: a system that names one of them oddly is not
    // understood here.
    for b in [Base::Home, Base::Roaming, Base::Local] {
        if let Err(r) = check_base(folders.base(b)) {
            refused.push(r);
        }
    }
    if !refused.is_empty() {
        return (out, refused);
    }
    for (_, base, rel) in ENTRIES.iter().filter(|(k, ..)| *k == kind) {
        match locate(folders, *base, rel) {
            Ok(Some(p)) => out.push(p),
            Ok(None) => {}
            Err(r) => refused.push(r),
        }
        // Also when the file itself is gone (it was read and set aside). A
        // link on the way is refused above, for the folder here.
        let (dir, name) = rel.rsplit_once('/').unwrap_or(("", rel));
        if name.contains('.')
            && let Ok(Some(dir)) = locate_parent(folders, *base, dir)
        {
            out.extend(backups(&dir.join(name)));
        }
    }
    if matches!(kind, Kind::Worlds | Kind::Routes) {
        for (base, rel) in WORLDS {
            match locate(folders, *base, rel) {
                Ok(Some(p)) if kind == Kind::Worlds => out.extend(downloaded(&p)),
                Ok(Some(p)) => studio_work(&p, 0, &mut out),
                Ok(None) => {}
                Err(r) => refused.push(r),
            }
        }
    }
    (out, refused)
}

/// Looks for a kind's data; deletes nothing.
pub fn find(folders: &Folders, kind: Kind) -> Found {
    let (items, refused) = items(folders, kind);
    let mut out = Found {
        refused,
        ..Found::default()
    };
    for p in items {
        let (files, bytes) = measure(&p);
        out.files += files;
        out.bytes += bytes;
        // The worlds as one folder: they are many files.
        let shown = match kind {
            Kind::Worlds => WORLDS
                .iter()
                .map(|(b, rel)| {
                    rel.split('/')
                        .fold(folders.base(*b).to_path_buf(), |d, x| d.join(x))
                })
                .find(|w| p.starts_with(w))
                .unwrap_or(p),
            _ => p,
        };
        if !out.paths.contains(&shown) {
            out.paths.push(shown);
        }
    }
    out
}

/// What a deletion did.
#[derive(Debug, Default)]
pub struct Report {
    pub deleted: Vec<PathBuf>,
    pub refused: Vec<Refusal>,
    pub failed: Vec<(PathBuf, String)>,
}

/// Removes a file, a link itself, or a folder with what is in it.
/// `std::fs::remove_dir_all` opens every folder by handle without following
/// links, also when one is swapped in meanwhile.
fn remove(p: &Path) -> io::Result<()> {
    let m = std::fs::symlink_metadata(p)?;
    if is_link(p)? {
        // The link goes, its target stays: a folder's link (Windows) is
        // removed as an empty folder, any other as a file.
        return std::fs::remove_file(p).or_else(|_| std::fs::remove_dir(p));
    }
    if m.is_dir() {
        std::fs::remove_dir_all(p)
    } else {
        std::fs::remove_file(p)
    }
}

/// Deletes the data of `kinds`. One entry that cannot be deleted (a file in
/// use) does not stop the others.
pub fn delete(folders: &Folders, kinds: &[Kind]) -> Report {
    let mut report = Report::default();
    // All looked for before the first goes: one kind's files say what
    // another one's are.
    let mut todo: Vec<PathBuf> = Vec::new();
    for kind in kinds {
        let (items, refused) = items(folders, *kind);
        todo.extend(items);
        for r in refused {
            if !report.refused.contains(&r) {
                report.refused.push(r);
            }
        }
    }
    let odd = |r: &Refusal| matches!(r, Refusal::Base(_));
    if kinds.is_empty() || report.refused.iter().any(odd) {
        return report;
    }
    for p in todo {
        match remove(&p) {
            Ok(()) => report.deleted.push(p),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => report.failed.push((p, e.to_string())),
        }
    }
    let worlds = kinds
        .iter()
        .any(|k| matches!(k, Kind::Worlds | Kind::Routes));
    for (base, rel) in WORLDS.iter().filter(|_| worlds) {
        if let Ok(Some(p)) = locate(folders, *base, rel) {
            remove_empty(&p, 0);
        }
    }
    for (base, rel) in PARENTS {
        if let Ok(Some(p)) = locate_parent(folders, *base, rel) {
            // Only an empty folder goes this way.
            let _ = std::fs::remove_dir(p);
        }
    }
    report
}

/// Removes the empty folders below `dir` (a world's whose files are gone);
/// links are not entered.
fn remove_empty(dir: &Path, depth: usize) {
    for d in listing(dir).0 {
        if depth < DEPTH {
            remove_empty(&d, depth + 1);
        }
        let _ = std::fs::remove_dir(d);
    }
}

/// [`locate`] for the parents (one part is enough there: they are removed
/// only when empty).
fn locate_parent(folders: &Folders, base: Base, rel: &str) -> Result<Option<PathBuf>, Refusal> {
    let mut p = folders.base(base).to_path_buf();
    for part in rel.split('/') {
        p.push(part);
        match is_link(&p) {
            Ok(true) => return Err(Refusal::Link(p)),
            Ok(false) => {}
            Err(_) => return Ok(None),
        }
    }
    Ok(Some(p))
}

/// Where the rider moved the OCW folder to (the pointer file, spec 3.2.4a),
/// only to say on the page that it stays.
pub fn moved_to(folders: &Folders) -> Option<String> {
    let text = std::fs::read_to_string(folders.roaming.join("ocw").join("location")).ok()?;
    let line = text.lines().map(str::trim).find(|l| !l.is_empty())?;
    Some(line.trim_matches('"').to_string())
}

/// Where a kind's data lies, short: `%USERPROFILE%\\OCW: Activities,
/// Profiles; %APPDATA%\\ocw: rides`.
pub fn places(folders: &Folders, paths: &[PathBuf]) -> String {
    let short = |p: &Path| {
        // The application data lies inside the home folder: it goes first.
        for (base, name) in [
            (&folders.roaming, "%APPDATA%"),
            (&folders.local, "%LOCALAPPDATA%"),
            (&folders.home, "%USERPROFILE%"),
        ] {
            if let Ok(rest) = p.strip_prefix(base) {
                return Path::new(name).join(rest).display().to_string();
            }
        }
        p.display().to_string()
    };
    let mut groups: Vec<(String, Vec<String>)> = Vec::new();
    for p in paths {
        let (Some(dir), Some(name)) = (p.parent(), p.file_name()) else {
            continue;
        };
        let (dir, name) = (short(dir), name.to_string_lossy().into_owned());
        match groups.iter_mut().find(|(d, _)| *d == dir) {
            Some((_, names)) => names.push(name),
            None => groups.push((dir, vec![name])),
        }
    }
    let groups: Vec<_> = groups
        .into_iter()
        .map(|(d, names)| format!("{d}: {}", names.join(", ")))
        .collect();
    groups.join("; ")
}

/// `1.2 GB`, `35 MB`, `4 KB` (decimal comma in German).
pub fn size(bytes: u64, german: bool) -> String {
    let b = bytes as f64;
    let s = if b >= 1e9 {
        format!("{:.1} GB", b / 1e9)
    } else if b >= 1e6 {
        format!("{:.0} MB", b / 1e6)
    } else {
        format!("{:.0} KB", (b / 1e3).ceil())
    };
    if german { s.replace('.', ",") } else { s }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// A made-up user "ada" with a file in every entry, beside files that
    /// are not ours.
    struct Home {
        _dir: tempfile::TempDir,
        f: Folders,
        outside: PathBuf,
    }

    fn put(p: &Path, text: &str) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    /// A downloaded world as the apps' cache has it.
    fn world(dir: &Path, files: &[(&str, &str)]) {
        let mut list = Vec::new();
        for (name, text) in files {
            put(&dir.join(name), text);
            let sum = sha256(&dir.join(name)).unwrap();
            list.push(serde_json::json!({"path": name, "size": text.len(), "sha256": sum}));
        }
        let m = serde_json::json!({"signed": {"id": "europe/liechtenstein", "files": list}});
        put(&dir.join(MANIFEST), &m.to_string());
    }

    fn is_file_name(rel: &str) -> bool {
        rel.rsplit('/').next().unwrap().contains('.')
    }

    fn home() -> Home {
        let dir = tempfile::Builder::new()
            .prefix("ocw-uninstall-")
            .tempdir()
            .unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let ada = root.join("Users").join("ada");
        let f = Folders {
            home: ada.clone(),
            roaming: ada.join("AppData").join("Roaming"),
            local: ada.join("AppData").join("Local"),
        };
        for (_, base, rel) in ENTRIES {
            let p = f.base(*base).join(rel);
            if is_file_name(rel) {
                put(&p, "x");
            } else {
                put(&p.join("deep").join("file.txt"), "12345");
            }
        }
        let worlds = f.roaming.join("ocw").join("worlds");
        world(
            &worlds.join("europe").join("liechtenstein").join("14"),
            &[("l.ocwpkg", "roads"), ("valley.gpx", "a route")],
        );
        put(&worlds.join("stream").join("ab").join("abcd"), "tile");
        put(&worlds.join("regions").join("regions.json"), "{}");
        put(&worlds.join(".partial").join("x@1").join("x.part"), "x");
        put(&worlds.join("world-list.json"), "{}");
        put(&worlds.join("routes").join("routes.json"), "{}");
        put(
            &worlds.join("routes").join("li").join("3").join("route.gpx"),
            "r",
        );
        let local = f.local.join("ocw").join("worlds");
        world(&local.join("andorra").join("27"), &[("a.ocwpkg", "a")]);
        // Not ours, or never deleted.
        put(&f.home.join("OCW").join("my notes.txt"), "notes");
        put(&f.home.join("Documents").join("a.txt"), "a");
        put(
            &f.home.join("Activities").join("other-app").join("b.fit"),
            "b",
        );
        put(&f.roaming.join("ocw").join("keys").join("world.key"), "k");
        put(&f.roaming.join("Other").join("c.txt"), "c");
        put(
            &f.local.join("ocw").join("material-sources").join("m.zip"),
            "m",
        );
        let outside = root.join("elsewhere");
        put(&outside.join("precious.fit"), "ride");
        Home {
            _dir: dir,
            f,
            outside,
        }
    }

    /// Every file below `p` with its text.
    fn tree(p: &Path) -> Vec<(PathBuf, String)> {
        let mut out = Vec::new();
        let mut todo = vec![p.to_path_buf()];
        while let Some(d) = todo.pop() {
            for e in fs::read_dir(d).unwrap().flatten() {
                if e.path().is_dir() {
                    todo.push(e.path());
                } else {
                    out.push((e.path(), fs::read_to_string(e.path()).unwrap()));
                }
            }
        }
        out.sort();
        out
    }

    fn left(h: &Home, kind: Kind) -> (u64, u64) {
        let f = find(&h.f, kind);
        (f.files, f.bytes)
    }

    #[cfg(unix)]
    fn link(target: &Path, at: &Path) {
        std::os::unix::fs::symlink(target, at).unwrap();
    }

    /// A junction: what a rider without administrator rights can make.
    #[cfg(windows)]
    fn link(target: &Path, at: &Path) {
        // cmd's mklink does not take the \\?\ form canonicalize gives.
        let plain = |p: &Path| p.display().to_string().replace(r"\\?\", "");
        let ok = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J", &plain(at), &plain(target)])
            .output()
            .unwrap();
        assert!(ok.status.success(), "{ok:?}");
    }

    #[test]
    fn kinds_are_read_strictly() {
        assert_eq!(parse_kinds("none"), Ok(vec![]));
        assert_eq!(parse_kinds(""), Ok(vec![]));
        assert_eq!(parse_kinds("worlds"), Ok(vec![Kind::Worlds]));
        assert_eq!(
            parse_kinds("worlds, rides,worlds"),
            Ok(vec![Kind::Rides, Kind::Worlds])
        );
        for bad in [
            "world",
            "all",
            "worlds,",
            "Rides",
            "rides;worlds",
            "C:\\",
            "*",
        ] {
            assert!(parse_kinds(bad).is_err(), "{bad}");
        }
        for kinds in [vec![], vec![Kind::Rides, Kind::Worlds], Kind::ALL.to_vec()] {
            assert_eq!(parse_kinds(&kinds_value(&kinds)), Ok(kinds));
        }
        let on: Vec<_> = Kind::ALL.into_iter().filter(|k| k.default_on()).collect();
        assert_eq!(on, [Kind::Worlds]);
    }

    /// The default: the downloaded worlds go; rides, settings, routes and
    /// the followed rides kept among the worlds stay.
    #[test]
    fn the_default_deletes_only_downloaded_worlds() {
        let h = home();
        let before = tree(&h.f.home);
        let r = delete(&h.f, &[Kind::Worlds]);
        assert!(r.refused.is_empty() && r.failed.is_empty(), "{r:?}");
        let after = tree(&h.f.home);
        let mut gone: Vec<_> = before.iter().filter(|x| !after.contains(x)).collect();
        gone.retain(|(p, _)| !p.components().any(|c| c.as_os_str() == "worlds"));
        assert!(gone.is_empty(), "{gone:?}");
        let worlds = h.f.roaming.join("ocw").join("worlds");
        let left: Vec<_> = tree(&worlds).into_iter().map(|(p, _)| p).collect();
        assert_eq!(left, [worlds.join("subscribed-rides.json")]);
        // The emptied folders too.
        assert!(!worlds.join("europe").exists() && !worlds.join("stream").exists());
        assert!(!h.f.local.join("ocw").join("worlds").exists());
    }

    /// OCW Studio saves beside the open world, also when that is a
    /// downloaded one: its patch, its routes and the packages it built are
    /// no download. The default uninstall leaves them, and everything else
    /// that was not downloaded; ticking *routes* deletes them.
    #[test]
    fn studio_work_beside_a_downloaded_world_is_no_download() {
        let h = home();
        let worlds = h.f.roaming.join("ocw").join("worlds");
        let li = worlds.join("europe").join("liechtenstein").join("14");
        let before = (left(&h, Kind::Routes), left(&h, Kind::Worlds));
        let work = [
            li.join("l.ocwpatch"),
            li.join("l.2-bridge.ocwpatch"),
            li.join("routes").join("mine.ocwroute"),
            li.join("patched").join("l.ocwpkg"),
            li.join("patched").join("l.ocwpkg.manifest.json"),
            worlds.join("routes").join("beside.ocwroute"),
        ];
        for w in &work {
            put(w, "mine");
        }
        // Saved by hand under a name of their own, and a downloaded route
        // changed in place.
        let other = [
            li.join("exported.gpx"),
            li.join("valley.gpx"),
            li.join("routes").join("notes.txt"),
        ];
        for o in &other {
            put(o, "my route");
        }
        assert_eq!(left(&h, Kind::Routes).0, before.0.0 + work.len() as u64);
        assert_eq!(left(&h, Kind::Worlds).0, before.1.0 - 1);

        let r = delete(&h.f, &[Kind::Worlds]);
        assert!(r.refused.is_empty() && r.failed.is_empty(), "{r:?}");
        for w in work.iter().chain(&other) {
            assert!(w.is_file(), "{}", w.display());
        }
        assert!(!li.join("l.ocwpkg").exists() && !li.join(MANIFEST).exists());
        assert!(!worlds.join("stream").exists());
        assert!(!worlds.join("routes").join("routes.json").exists());

        // Found again without the world, by a second uninstall.
        let r = delete(&h.f, &[Kind::Routes]);
        assert!(r.refused.is_empty() && r.failed.is_empty(), "{r:?}");
        for w in &work {
            assert!(!w.exists(), "{}", w.display());
        }
        for o in &other {
            assert!(o.is_file(), "{}", o.display());
        }
    }

    /// A world whose manifest cannot be read, or names files elsewhere.
    #[test]
    fn a_manifest_decides_only_about_files_beside_it() {
        let h = home();
        let li =
            h.f.roaming
                .join("ocw")
                .join("worlds")
                .join("europe")
                .join("liechtenstein");
        put(&li.join("15").join(MANIFEST), "no json");
        put(&li.join("15").join("l.ocwpkg"), "roads");
        let ride = h.outside.join("precious.fit");
        let sum = sha256(&ride).unwrap();
        let names = [
            ride.display().to_string(),
            "../precious.fit".into(),
            "..\\precious.fit".into(),
            "..".into(),
            String::new(),
        ];
        let files: Vec<_> = names
            .iter()
            .map(|n| serde_json::json!({"path": n, "size": 4, "sha256": sum}))
            .collect();
        put(&li.join("precious.fit"), "ride");
        put(
            &li.join("16").join(MANIFEST),
            &serde_json::json!({"signed": {"files": files}}).to_string(),
        );
        delete(&h.f, &[Kind::Worlds]);
        assert!(ride.is_file() && li.join("precious.fit").is_file());
        assert!(li.join("15").join("l.ocwpkg").is_file());
        assert!(!li.join("16").exists() && !li.join("14").exists());
    }

    /// A settings file's numbered backups can hold a sign-in, too.
    #[test]
    fn backups_go_with_their_file() {
        let h = home();
        let ocw = h.f.roaming.join("ocw");
        fs::remove_file(ocw.join("strava-token.toml")).unwrap();
        let old = [
            "strava-token.toml.bak",
            "strava-token.toml.bak.2",
            "secrets.toml.bak.13",
        ];
        let foreign = ["secrets.toml.bak.old", "secrets.toml.backup", "mine.bak"];
        for n in old.iter().chain(&foreign) {
            put(&ocw.join(n), "token");
        }
        let r = delete(&h.f, &[Kind::Settings]);
        assert!(r.failed.is_empty(), "{r:?}");
        assert!(old.iter().all(|n| !ocw.join(n).exists()));
        assert!(foreign.iter().all(|n| ocw.join(n).is_file()));
    }

    #[test]
    fn each_kind_deletes_its_own_and_nothing_else() {
        for kind in Kind::ALL {
            let h = home();
            let others: Vec<_> = Kind::ALL
                .into_iter()
                .filter(|k| *k != kind)
                .map(|k| (k, left(&h, k)))
                .collect();
            let r = delete(&h.f, &[kind]);
            assert!(r.refused.is_empty() && r.failed.is_empty(), "{r:?}");
            assert_eq!(find(&h.f, kind).files, 0, "{kind:?}");
            for (k, n) in others {
                assert_eq!(left(&h, k), n, "{kind:?} touched {k:?}");
            }
        }
    }

    /// All ticked: only what is not ours is left, and the signing keys.
    #[test]
    fn everything_ticked_leaves_foreign_files_and_keys() {
        let h = home();
        let r = delete(&h.f, &Kind::ALL);
        assert!(r.refused.is_empty() && r.failed.is_empty(), "{r:?}");
        let names: Vec<_> = tree(&h.f.home)
            .iter()
            .map(|(p, _)| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        let mut names = names;
        names.sort();
        assert_eq!(
            names,
            [
                "a.txt",
                "b.fit",
                "c.txt",
                "m.zip",
                "my notes.txt",
                "world.key"
            ]
        );
        // Empty ones of ours go too; nothing to delete is no error.
        fs::remove_file(h.f.home.join("OCW").join("my notes.txt")).unwrap();
        let again = delete(&h.f, &Kind::ALL);
        assert!(again.deleted.is_empty() && again.failed.is_empty());
        assert!(!h.f.home.join("OCW").exists());
        assert!(h.f.home.exists() && h.f.roaming.exists());
    }

    #[test]
    fn nothing_ticked_deletes_nothing() {
        let h = home();
        let before = tree(&h.f.home);
        let r = delete(&h.f, &[]);
        assert!(r.deleted.is_empty());
        assert_eq!(tree(&h.f.home), before);
    }

    /// An entry that is a link, one behind a link, a link inside a deleted
    /// folder: what they point to stays, always.
    #[test]
    fn links_are_never_followed() {
        let h = home();
        // The entry itself.
        let act = h.f.home.join("OCW").join("Activities");
        fs::remove_dir_all(&act).unwrap();
        link(&h.outside, &act);
        // Inside a folder that goes.
        let inside =
            h.f.roaming
                .join("ocw")
                .join("rides")
                .join("deep")
                .join("there");
        link(&h.outside, &inside);
        let found = find(&h.f, Kind::Rides);
        assert_eq!(found.refused, [Refusal::Link(act.clone())]);
        let r = delete(&h.f, &Kind::ALL);
        assert_eq!(r.refused, [Refusal::Link(act)]);
        assert!(r.failed.is_empty(), "{r:?}");
        assert!(!h.f.roaming.join("ocw").join("rides").exists());
        assert_eq!(tree(&h.outside).len(), 1);

        // The whole OCW folder is a link: none of it is touched.
        let h = home();
        let ocw = h.f.home.join("OCW");
        fs::remove_dir_all(&ocw).unwrap();
        put(&h.outside.join("Profiles").join("p.toml"), "p");
        link(&h.outside, &ocw);
        let r = delete(&h.f, &Kind::ALL);
        assert!(!r.refused.is_empty());
        assert!(r.refused.iter().all(|x| *x == Refusal::Link(ocw.clone())));
        assert_eq!(tree(&h.outside).len(), 2);
        // The link itself is still there. Asked of the link and not through
        // it: in an SSH session Windows follows no junction that a user
        // without administrator rights made (error 448), so on our build
        // machine this test shows that links are seen and refused, and the
        // one on Linux that nothing behind them goes.
        assert!(is_link(&ocw).unwrap());
    }

    #[test]
    fn odd_system_folders_delete_nothing() {
        let good = home();
        let bads: &[&str] = if cfg!(windows) {
            &[
                "",
                r"C:\",
                r"C:\ada",
                "ada",
                r"C:ada\b",
                r"C:\Users\ada\..",
                r"\\?\C:\",
            ]
        } else {
            &["", "/", "/root", "ada/b", "/home/ada/.."]
        };
        for bad in bads {
            assert!(check_base(Path::new(bad)).is_err(), "{bad}");
            for which in 0..3 {
                let mut f = good.f.clone();
                *[&mut f.home, &mut f.roaming, &mut f.local][which] = PathBuf::from(bad);
                let before = tree(&good.f.home);
                let r = delete(&f, &Kind::ALL);
                assert!(r.deleted.is_empty() && !r.refused.is_empty(), "{bad}");
                assert_eq!(tree(&good.f.home), before);
                // And the page is told so, for every kind.
                let found = find(&f, Kind::Worlds);
                assert_eq!(found.files, 0, "{bad}");
                assert!(matches!(found.refused[..], [Refusal::Base(_), ..]));
            }
        }
        assert!(check_base(&good.f.home).is_ok());
    }

    /// The table: below one of our own folders, no way up, no entry inside
    /// another one but the listed exception, the keys and the pointer not
    /// in it.
    #[test]
    fn the_table_names_only_ocw_folders() {
        for (i, (_, base, rel)) in ENTRIES.iter().enumerate() {
            let parts: Vec<_> = rel.split('/').collect();
            assert!(parts.len() >= 2, "{rel}");
            assert!(parts.iter().all(|p| !p.is_empty() && !p.contains("..")));
            assert!(!rel.contains('\\') && !rel.contains(':') && !rel.contains('*'));
            assert!(
                parts[0].eq_ignore_ascii_case("ocw") || *rel == "Activities/OCW",
                "{rel}"
            );
            assert!(!["location", "keys"].contains(&parts[1]), "{rel}");
            for (j, (_, b2, r2)) in ENTRIES.iter().enumerate() {
                if i != j && base == b2 {
                    assert!(!rel.eq_ignore_ascii_case(r2), "{rel} twice");
                    if let Some(name) = rel.strip_prefix(&format!("{r2}/")) {
                        panic!("{rel} in {r2}: {name}");
                    }
                }
            }
        }
        // The worlds have rules of their own, never a row.
        for (k, _, rel) in ENTRIES {
            assert!(*k != Kind::Worlds && *rel != "ocw/worlds", "{rel}");
        }
    }

    /// Every folder the apps keep the rider's data in has a checkbox; what
    /// they never move (the pointer, the signing keys) has none.
    #[test]
    fn the_table_covers_the_apps_folders() {
        use ocw_worldstore::home as apps;
        let has = |b: Base, rel: String| ENTRIES.iter().any(|(_, x, r)| *x == b && *r == rel);
        for s in apps::SUBFOLDERS {
            assert!(has(Base::Home, format!("{}/{s}", apps::FOLDER)), "{s}");
        }
        for (s, _) in apps::OLD_DATA {
            assert!(has(Base::Roaming, format!("ocw/{s}")), "{s}");
        }
        for s in apps::OLD_CONFIG_DIRS {
            assert!(has(Base::Roaming, format!("ocw/{s}")), "{s}");
        }
        for s in apps::STAYS_IN_SYSTEM_CONFIG {
            assert!(!has(Base::Roaming, format!("ocw/{s}")), "{s}");
        }
    }

    /// The names of the caches and of Studio's files are the apps' own.
    #[test]
    fn the_worlds_folder_is_the_apps_one() {
        use ocw_worldstore as ws;
        assert_eq!(MANIFEST, ws::cache::MANIFEST_FILE);
        assert!(CACHES.contains(&ws::stream::disk::STREAM_DIR));
        let cache = ws::WorldCache::new("/c");
        let partial = cache.partial_dir("a/b", 1);
        let first = partial.strip_prefix("/c").unwrap().components().next();
        assert!(CACHES.iter().any(|c| first.unwrap().as_os_str() == *c));
        assert!(LIBRARY_FILES.contains(&ws::route_library::ROUTES_FILE));
        assert!(LIBRARY_FILES.contains(&ws::route_library::ROUTE_FILE));
        // A world the cache itself lists is one this program sees, by a
        // manifest the apps wrote.
        let h = home();
        let root = h.f.roaming.join("ocw").join("worlds");
        let made = ws::WorldCache::new(&root).dir("europe/made-up", 3);
        let mut m = ocw_world::manifest::Manifest::new(
            "europe/made-up",
            "Made up",
            3,
            0,
            "test",
            vec![ocw_world::manifest::Attribution::openstreetmap()],
        )
        .unwrap();
        m.add_file("made-up.ocwpkg", b"roads").unwrap();
        put(&made.join("made-up.ocwpkg"), "roads");
        let json = ocw_world::manifest::SignedManifest::unsigned(&m).to_json();
        put(&made.join(MANIFEST), &json);
        assert_eq!(world_files(&made).len(), 2);
        delete(&h.f, &[Kind::Worlds]);
        assert!(!made.exists());
        // Where OCW Studio saves (its own functions are in a Bevy app).
        assert_eq!(PATCH, ocw_world::patch::EXTENSION);
        assert_eq!(
            ROUTE,
            ocw_world::formats::TrackFormat::GraphRoute.extension()
        );
        let routes = include_str!("../../studio/src/routes.rs");
        let build = include_str!("../../studio/src/build.rs");
        assert!(routes.contains(&format!(".join(\"{ROUTES}\")")));
        assert!(build.contains(&format!("dir.join(\"{PATCHED}\")")));
    }

    #[test]
    fn sizes_and_the_moved_folder() {
        let h = home();
        let w = find(&h.f, Kind::Worlds);
        // Shown as the two folders; the followed rides are not counted.
        assert_eq!((w.files, w.paths.len()), (11, 2));
        let sep = std::path::MAIN_SEPARATOR;
        assert_eq!(
            places(&h.f, &w.paths),
            format!("%APPDATA%{sep}ocw: worlds; %LOCALAPPDATA%{sep}ocw: worlds")
        );
        assert_eq!(size(1_234_000_000, false), "1.2 GB");
        assert_eq!(size(1_234_000_000, true), "1,2 GB");
        assert_eq!(size(35_400_000, false), "35 MB");
        assert_eq!(size(10, false), "1 KB");
        assert_eq!(moved_to(&h.f), None);
        put(
            &h.f.roaming.join("ocw").join("location"),
            "D:\\Rides\\OCW\n",
        );
        assert_eq!(moved_to(&h.f).as_deref(), Some("D:\\Rides\\OCW"));
        delete(&h.f, &Kind::ALL);
        assert_eq!(moved_to(&h.f).as_deref(), Some("D:\\Rides\\OCW"));
    }
}
