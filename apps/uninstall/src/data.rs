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
//! - An unknown kind deletes nothing ([`parse_kinds`]); an upgrade or a
//!   repair never gets here (the installer's condition) and is refused once
//!   more by the program (`--upgrading`).

use std::io;
use std::path::{Component, Path, PathBuf};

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
/// cannot be made again) and whatever else lies there.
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
    (Kind::Settings, Base::Roaming, "ocw/ocw.toml.bak"),
    (Kind::Settings, Base::Roaming, "ocw/secrets.toml"),
    (Kind::Settings, Base::Roaming, "ocw/secrets.toml.bak"),
    (Kind::Settings, Base::Roaming, "ocw/settings.toml"),
    (Kind::Settings, Base::Roaming, "ocw/settings.toml.bak"),
    (Kind::Settings, Base::Roaming, "ocw/kiosk-settings.toml"),
    (Kind::Settings, Base::Roaming, "ocw/kiosk-settings.toml.bak"),
    (Kind::Settings, Base::Roaming, "ocw/riders.toml"),
    (Kind::Settings, Base::Roaming, "ocw/riders.toml.bak"),
    (Kind::Settings, Base::Roaming, "ocw/devices.toml"),
    (Kind::Settings, Base::Roaming, "ocw/devices.toml.bak"),
    (Kind::Settings, Base::Roaming, "ocw/joins.txt"),
    (Kind::Settings, Base::Roaming, "ocw/joins.txt.bak"),
    (Kind::Settings, Base::Roaming, "ocw/strava.toml"),
    (Kind::Settings, Base::Roaming, "ocw/strava.toml.bak"),
    (Kind::Settings, Base::Roaming, "ocw/strava-token.toml"),
    (Kind::Settings, Base::Roaming, "ocw/strava-token.toml.bak"),
    (Kind::Settings, Base::Roaming, "ocw/strava-sync.toml"),
    (Kind::Settings, Base::Roaming, "ocw/strava-manual.toml"),
    (Kind::Settings, Base::Roaming, "ocw/account.json"),
    (Kind::Settings, Base::Roaming, "ocw/account.json.bak"),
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
    (Kind::Worlds, Base::Roaming, "ocw/worlds"),
    (Kind::Worlds, Base::Local, "ocw/worlds"),
];

/// Entries of another kind inside a folder of [`ENTRIES`]: they stay when
/// only the folder's kind is deleted (the rides a rider follows are kept
/// among the worlds).
pub const KEPT_INSIDE: &[(&str, &str)] = &[("ocw/worlds", "subscribed-rides.json")];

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

/// Looks for a kind's data; deletes nothing.
pub fn find(folders: &Folders, kind: Kind) -> Found {
    let mut out = Found::default();
    for (_, base, rel) in ENTRIES.iter().filter(|(k, ..)| *k == kind) {
        match locate(folders, *base, rel) {
            Ok(Some(p)) => {
                let (mut files, mut bytes) = measure(&p);
                for (dir, name) in KEPT_INSIDE.iter().filter(|(d, _)| d == rel) {
                    debug_assert!(!dir.is_empty());
                    let (n, b) = measure(&p.join(name));
                    files -= n;
                    bytes -= b;
                }
                if files > 0 || !KEPT_INSIDE.iter().any(|(d, _)| d == rel) {
                    out.files += files;
                    out.bytes += bytes;
                    out.paths.push(p);
                }
            }
            Ok(None) => {}
            Err(r) => out.refused.push(r),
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
    // All three or nothing: a system that names one of them oddly is not
    // understood here.
    for b in [Base::Home, Base::Roaming, Base::Local] {
        if let Err(r) = check_base(folders.base(b)) {
            report.refused.push(r);
        }
    }
    if !report.refused.is_empty() || kinds.is_empty() {
        return report;
    }
    for (_, base, rel) in ENTRIES.iter().filter(|(k, ..)| kinds.contains(k)) {
        let p = match locate(folders, *base, rel) {
            Ok(Some(p)) => p,
            Ok(None) => continue,
            Err(r) => {
                report.refused.push(r);
                continue;
            }
        };
        let kept: Vec<&str> = KEPT_INSIDE
            .iter()
            .filter(|(d, _)| d == rel)
            .map(|(_, n)| *n)
            .collect();
        let parts: Vec<PathBuf> = if kept.is_empty() {
            vec![p]
        } else {
            match std::fs::read_dir(&p) {
                Ok(rd) => rd
                    .flatten()
                    .filter(|e| !kept.iter().any(|k| e.file_name() == *k))
                    .map(|e| e.path())
                    .collect(),
                Err(e) => {
                    report.failed.push((p, e.to_string()));
                    continue;
                }
            }
        };
        for part in parts {
            match remove(&part) {
                Ok(()) => report.deleted.push(part),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => report.failed.push((part, e.to_string())),
            }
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

    fn left(h: &Home, kind: Kind) -> usize {
        ENTRIES
            .iter()
            .filter(|(k, b, r)| *k == kind && h.f.base(*b).join(r).exists())
            .count()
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
        let gone: Vec<_> = before.iter().filter(|x| !after.contains(x)).collect();
        assert_eq!(gone.len(), 2, "{gone:?}");
        assert!(
            gone.iter()
                .all(|(p, _)| p.components().any(|c| c.as_os_str() == "worlds"))
        );
        let followed =
            h.f.roaming
                .join("ocw")
                .join("worlds")
                .join("subscribed-rides.json");
        assert!(followed.is_file());
        assert!(!h.f.local.join("ocw").join("worlds").exists());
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
                        assert!(KEPT_INSIDE.contains(&(*r2, name)), "{rel} in {r2}");
                    }
                }
            }
        }
        for (dir, name) in KEPT_INSIDE {
            let rel = format!("{dir}/{name}");
            assert!(ENTRIES.iter().any(|(_, _, r)| *r == rel));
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

    #[test]
    fn sizes_and_the_moved_folder() {
        let h = home();
        let w = find(&h.f, Kind::Worlds);
        // Two folders with one file of 5 bytes; the followed rides are not
        // counted as worlds.
        assert_eq!((w.files, w.bytes, w.paths.len()), (2, 10, 2));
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
