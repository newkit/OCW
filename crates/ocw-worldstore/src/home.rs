//! The one folder for the user's data, `~/OCW` (spec 3.2.4a), found the
//! same way by the game, OCW Studio and the game server:
//!
//! ```text
//! ~/OCW/
//!   Activities/   one folder per ride (FIT, media/)
//!   Routes/       imported GPX, the rider's own routes
//!   Workouts/
//!   Profiles/     local rider data: ride records, ghosts, camera paths, the wallet
//!   Studio/       OCW Studio's projects and autosaves
//!   config/       ocw.toml, secrets.toml, trusted keys, …
//! ```
//!
//! **Where it is** ([`UserDirs::resolve`]): `OCW_HOME` (tests, kiosks),
//! else the one-line pointer file `location` in the system's config folder
//! (`~/.config/ocw/location`, `%APPDATA%\ocw\location`, `~/Library/
//! Application Support/ocw/location`; written only when the folder is not
//! the default, [`write_pointer`]), else `$HOME/OCW` / `%USERPROFILE%\OCW`.
//!
//! **Before the move** ([`Source::Legacy`]): while there is no `~/OCW` yet
//! and data lies in the old places (`~/.config/ocw/`, the user files of
//! `~/.local/share/ocw/`, `~/Activities/OCW/` or the old setting
//! `activities.folder`), the app keeps using the old places until the
//! rider answers the first-start question; *Never* (`[files] migrate =
//! "never"` in the old `ocw.toml`) keeps them for good.
//!
//! **Test overrides:** `OCW_CONFIG_DIR` names the config folder alone,
//! `OCW_DATA_DIR` the folder of the ride records, ghosts, camera paths,
//! the wallet, `routes/`, `workouts/` and Studio's autosaves (the old data
//! folder's layout, which the test scripts read), `OCW_ACTIVITIES_DIR` the
//! activities.
//!
//! Outside, in the system folders: the world cache, logs, the host's
//! certificate, performance logs and diagnostic reports.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The environment variable that names the folder (tests, kiosks).
pub const ENV_HOME: &str = "OCW_HOME";
/// The config folder alone (tests; spec 3.2.4).
pub const ENV_CONFIG: &str = "OCW_CONFIG_DIR";
/// The old data folder's layout (test scripts).
pub const ENV_DATA: &str = "OCW_DATA_DIR";
/// The activities alone (test scripts).
pub const ENV_ACTIVITIES: &str = "OCW_ACTIVITIES_DIR";
/// The pointer file in the system's config folder.
pub const POINTER: &str = "location";
/// The folder's name in the home folder.
pub const FOLDER: &str = "OCW";

pub const ACTIVITIES: &str = "Activities";
pub const ROUTES: &str = "Routes";
pub const WORKOUTS: &str = "Workouts";
pub const PROFILES: &str = "Profiles";
pub const STUDIO: &str = "Studio";
pub const CONFIG: &str = "config";
/// The planned rides' calendar files (spec 3.2.8 stage 7).
pub const CALENDAR: &str = "Calendar";
/// The folders of the layout, in the order they are moved.
pub const SUBFOLDERS: [&str; 7] = [
    CONFIG, ACTIVITIES, ROUTES, WORKOUTS, PROFILES, STUDIO, CALENDAR,
];

/// The old config folder's entries that stay in the system's config folder
/// (the pointer itself, the world builder's signing keys).
pub const STAYS_IN_SYSTEM_CONFIG: &[&str] = &[POINTER, "keys"];

/// How the folder was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// `OCW_HOME`.
    Env,
    /// The pointer file `location`.
    Pointer,
    /// `$HOME/OCW`.
    Default,
    /// Not moved yet: the old places (spec 3.2.4a *First start*).
    Legacy,
}

/// The system's folders OCW finds its things by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct System {
    /// The user's home folder.
    pub home: Option<PathBuf>,
    /// `<config dir>/ocw` (the pointer file; the old config folder).
    pub config: Option<PathBuf>,
    /// `<data dir>/ocw` (the old data folder; the world cache stays).
    pub data: Option<PathBuf>,
}

impl System {
    /// This machine's.
    pub fn current() -> Self {
        Self {
            home: dirs::home_dir(),
            config: dirs::config_dir().map(|d| d.join("ocw")),
            data: dirs::data_dir().map(|d| d.join("ocw")),
        }
    }

    /// All below one folder (tests): `home/`, `home/.config/ocw`,
    /// `home/.local/share/ocw`.
    pub fn under(home: &Path) -> Self {
        Self {
            home: Some(home.to_path_buf()),
            config: Some(home.join(".config").join("ocw")),
            data: Some(home.join(".local").join("share").join("ocw")),
        }
    }

    /// `$HOME/OCW`.
    pub fn default_root(&self) -> Option<PathBuf> {
        self.home.as_ref().map(|h| h.join(FOLDER))
    }

    /// The pointer file's path.
    pub fn pointer_file(&self) -> Option<PathBuf> {
        self.config.as_ref().map(|c| c.join(POINTER))
    }

    /// The folder the pointer file names (`~/…` below the home folder).
    pub fn pointer(&self) -> Option<PathBuf> {
        let text = std::fs::read_to_string(self.pointer_file()?).ok()?;
        let line = text.lines().map(str::trim).find(|l| !l.is_empty())?;
        expand(line, self.home.as_deref()).filter(|p| p.is_absolute())
    }

    /// The old `ocw.toml` (`<config dir>/ocw/ocw.toml`) as a table.
    fn old_config(&self) -> Option<toml::Table> {
        let text = std::fs::read_to_string(self.config.as_ref()?.join("ocw.toml")).ok()?;
        text.parse().ok()
    }

    /// The old activities folder: the old setting `activities.folder`
    /// (`[settings.activities] folder`), else `~/Activities/OCW`.
    pub fn old_activities(&self) -> Option<PathBuf> {
        let set = self.old_config().and_then(|t| {
            t.get("settings")?
                .get("activities")?
                .get("folder")?
                .as_str()
                .map(str::to_string)
        });
        match set.as_deref().map(str::trim) {
            Some(s) if !s.is_empty() && s != "default" => expand(s, self.home.as_deref()),
            _ => Some(self.home.as_ref()?.join("Activities").join("OCW")),
        }
    }

    /// Whether the rider answered *Never* to the move (`[files] migrate =
    /// "never"` in the old `ocw.toml`).
    pub fn move_declined(&self) -> bool {
        self.old_config()
            .and_then(|t| {
                t.get("files")?
                    .get("migrate")?
                    .as_str()
                    .map(|s| s == "never")
            })
            .unwrap_or(false)
    }
}

/// `~`, `~/…` below `home`, else the path as given.
pub fn expand(s: &str, home: Option<&Path>) -> Option<PathBuf> {
    let s = s.trim().trim_matches('"');
    if s.is_empty() {
        return None;
    }
    if s == "~" {
        return home.map(Path::to_path_buf);
    }
    if let Some(rest) = s.strip_prefix("~/").or_else(|| s.strip_prefix("~\\")) {
        return home.map(|h| h.join(rest));
    }
    Some(PathBuf::from(s))
}

/// The entries of the old data folder that are the user's (moved into
/// `~/OCW`) and where each goes; everything else there (the world cache,
/// reports, performance logs, voice's files) stays.
pub const OLD_DATA: &[(&str, &str)] = &[
    ("rides", "Profiles/rides"),
    ("ghosts", "Profiles/ghosts"),
    ("camera-paths", "Profiles/camera-paths"),
    ("workshop.toml", "Profiles/workshop.toml"),
    ("hearts-ledger.jsonl", "Profiles/hearts-ledger.jsonl"),
    ("training", "Profiles/training"),
    // The training history (`<rider>.json`), next to the ride records.
    ("history", "Profiles/history"),
    ("routes", "Routes"),
    ("workouts", "Workouts"),
    ("studio", "Studio"),
    ("trusted-keys.json", "config/trusted-keys.json"),
];

/// Where each kind of the user's files goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserDirs {
    /// The OCW folder (`~/OCW`; in [`Source::Legacy`] where it will be).
    pub root: PathBuf,
    pub source: Source,
    /// `ocw.toml`, `secrets.toml`, fonts.
    pub config: PathBuf,
    pub activities: PathBuf,
    pub routes: PathBuf,
    pub workouts: PathBuf,
    /// Ride records (`rides/`), ghosts, camera paths, the wallet.
    pub profiles: PathBuf,
    /// OCW Studio's settings and projects.
    pub studio: PathBuf,
    /// OCW Studio's autosaves.
    pub autosave: PathBuf,
    /// The trusted user keys (`trusted-keys.json`).
    pub trusted_keys: PathBuf,
    /// The trusted roots' folder.
    pub trusted_roots: PathBuf,
}

impl UserDirs {
    /// The layout of spec 3.2.4a below `root`.
    pub fn at(root: &Path, source: Source) -> Self {
        let config = root.join(CONFIG);
        let studio = root.join(STUDIO);
        Self {
            root: root.to_path_buf(),
            source,
            activities: root.join(ACTIVITIES),
            routes: root.join(ROUTES),
            workouts: root.join(WORKOUTS),
            profiles: root.join(PROFILES),
            autosave: studio.join("autosave"),
            studio,
            trusted_keys: config.join("trusted-keys.json"),
            trusted_roots: config.join("trusted-roots"),
            config,
        }
    }

    /// The places before v9.04 (`root`: where the folder will be).
    pub fn legacy(sys: &System, root: &Path) -> Option<Self> {
        let config = sys.config.clone()?;
        let data = sys.data.clone()?;
        Some(Self {
            root: root.to_path_buf(),
            source: Source::Legacy,
            activities: sys.old_activities()?,
            routes: data.join("routes"),
            workouts: data.join("workouts"),
            studio: config.join("studio"),
            autosave: data.join("studio").join("autosave"),
            trusted_keys: data.join("trusted-keys.json"),
            trusted_roots: config.join("trusted-roots"),
            profiles: data,
            config,
        })
    }

    /// The folder on this machine (`None`: no home folder).
    pub fn resolve() -> Option<Self> {
        Self::resolve_with(&System::current(), &|k| std::env::var_os(k))
    }

    /// The folder for `sys` and the environment `env`.
    pub fn resolve_with(sys: &System, env: &dyn Fn(&str) -> Option<OsString>) -> Option<Self> {
        let set = |k: &str| env(k).filter(|v| !v.is_empty()).map(PathBuf::from);
        let base = if let Some(root) = set(ENV_HOME) {
            Self::at(&root, Source::Env)
        } else if let Some(root) = sys.pointer() {
            Self::at(&root, Source::Pointer)
        } else {
            let root = sys.default_root()?;
            if !is_ocw_folder(&root) && old_data_present(sys) {
                Self::legacy(sys, &root)?
            } else {
                Self::at(&root, Source::Default)
            }
        };
        Some(base.with_overrides(&set))
    }

    /// The test overrides (`OCW_CONFIG_DIR`, `OCW_DATA_DIR`,
    /// `OCW_ACTIVITIES_DIR`).
    fn with_overrides(mut self, set: &dyn Fn(&str) -> Option<PathBuf>) -> Self {
        if let Some(c) = set(ENV_CONFIG) {
            self.studio = c.join("studio");
            self.trusted_roots = c.join("trusted-roots");
            self.config = c;
        }
        if let Some(d) = set(ENV_DATA) {
            self.routes = d.join("routes");
            self.workouts = d.join("workouts");
            self.autosave = d.join("studio").join("autosave");
            self.trusted_keys = d.join("trusted-keys.json");
            self.profiles = d;
        }
        if let Some(a) = set(ENV_ACTIVITIES) {
            self.activities = a;
        }
        self
    }

    /// The ride records (the history's FIT files and sidecars).
    pub fn rides(&self) -> PathBuf {
        self.profiles.join("rides")
    }

    /// The planned rides' calendar files: in the OCW folder, before the move
    /// and in a test's data folder beside the other data.
    pub fn calendar(&self) -> PathBuf {
        if self.profiles == self.root.join(PROFILES) {
            self.root.join(CALENDAR)
        } else {
            self.profiles.join("calendar")
        }
    }

    pub fn ghosts(&self) -> PathBuf {
        self.profiles.join("ghosts")
    }

    pub fn camera_paths(&self) -> PathBuf {
        self.profiles.join("camera-paths")
    }

    /// Whether the first-start question is due: the old places are in use
    /// and the rider has not said *Never*.
    pub fn move_pending(&self, sys: &System) -> bool {
        self.source == Source::Legacy && !sys.move_declined()
    }
}

/// Whether `root` is already an OCW folder (one of its folders is there).
pub fn is_ocw_folder(root: &Path) -> bool {
    SUBFOLDERS.iter().any(|s| root.join(s).is_dir())
}

/// Folders of the old config folder that are moved into `config/` (its
/// files are moved too; other folders – the signing keys – stay).
pub const OLD_CONFIG_DIRS: &[&str] = &["fonts", "trusted-roots"];

/// The steps that move the old config and data folders' user files into
/// `dest` (spec 3.2.4a *First start*): every entry of [`OLD_DATA`] to its
/// place, the old config folder's files and [`OLD_CONFIG_DIRS`] into
/// `config/`, its `studio/` into `Studio/`. The pointer, the signing keys,
/// the world cache and other system files stay. (On macOS both old folders
/// are one: each entry is moved once.) The activities are not part of it
/// (their folders are renamed by the app, `ocw_client::files`).
pub fn old_place_steps(sys: &System, dest: &UserDirs) -> Vec<Step> {
    let mut out = Vec::new();
    let root = &dest.root;
    if let Some(d) = &sys.data {
        for (name, to) in OLD_DATA {
            let from = d.join(name);
            if from.exists() {
                out.extend(tree_steps(&from, &root.join(to)));
            }
        }
    }
    if let Some(c) = &sys.config
        && let Ok(rd) = std::fs::read_dir(c)
    {
        let shared = sys.data.as_ref() == Some(c);
        let mut entries: Vec<_> = rd.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = e.file_name().to_string_lossy().into_owned();
            if STAYS_IN_SYSTEM_CONFIG.contains(&name.as_str())
                || (shared && OLD_DATA.iter().any(|(n, _)| *n == name))
            {
                continue;
            }
            let p = e.path();
            if name == "studio" && p.is_dir() {
                out.extend(tree_steps(&p, &dest.studio));
            } else if p.is_file() || OLD_CONFIG_DIRS.contains(&name.as_str()) {
                out.extend(tree_steps(&p, &dest.config.join(&name)));
            }
        }
    }
    out
}

/// The old folders a move from the old places leaves to tidy up (removed
/// when empty).
pub fn old_place_folders(sys: &System) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(d) = &sys.data {
        out.extend(OLD_DATA.iter().map(|(n, _)| d.join(n)));
    }
    if let Some(c) = &sys.config {
        out.extend(OLD_CONFIG_DIRS.iter().map(|n| c.join(n)));
        out.push(c.join("studio"));
    }
    out
}

/// Whether the user's data lies in the old places.
pub fn old_data_present(sys: &System) -> bool {
    let Some(root) = sys.default_root() else {
        return false;
    };
    let activities = sys
        .old_activities()
        .and_then(|a| std::fs::read_dir(a).ok())
        .is_some_and(|mut r| r.next().is_some());
    activities || !old_place_steps(sys, &UserDirs::at(&root, Source::Default)).is_empty()
}

/// Writes the pointer file for `root` – or removes it when `root` is the
/// default (spec 3.2.4a: written only when not the default).
pub fn write_pointer(sys: &System, root: &Path) -> std::io::Result<()> {
    let Some(file) = sys.pointer_file() else {
        return Err(std::io::Error::other("no config folder for the pointer"));
    };
    if sys.default_root().as_deref() == Some(root) {
        return match std::fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&file, format!("{}\n", root.display()))
}

/// The folder as the rider sees it: `~/OCW` below the home folder, else
/// the whole path.
pub fn display(path: &Path, home: Option<&Path>) -> String {
    match home.and_then(|h| path.strip_prefix(h).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".into(),
        Some(rest) => {
            let parts: Vec<String> = rest
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect();
            format!("~/{}", parts.join("/"))
        }
        None => path.display().to_string(),
    }
}

/// One file of a move: from, to.
pub type Step = (PathBuf, PathBuf);

/// What a move did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MoveReport {
    /// Files copied and checked.
    pub files: usize,
    pub bytes: u64,
    /// Old files that could not be deleted after the copy (left there).
    pub left: Vec<PathBuf>,
}

/// A move that stopped part way: nothing old was deleted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveError {
    /// What failed.
    pub error: String,
    /// The files copied before it (they stay in the new place too).
    pub copied: usize,
}

impl std::fmt::Display for MoveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} ({} files copied before it; every file is still in its old place)",
            self.error, self.copied
        )
    }
}

/// Every file below `from` (recursively) with its path below `to`.
pub fn tree_steps(from: &Path, to: &Path) -> Vec<Step> {
    let mut out = Vec::new();
    if from.is_file() {
        out.push((from.to_path_buf(), to.to_path_buf()));
        return out;
    }
    let Ok(rd) = std::fs::read_dir(from) else {
        return out;
    };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let p = e.path();
        let t = to.join(e.file_name());
        if p.is_dir() {
            out.extend(tree_steps(&p, &t));
        } else {
            out.push((p, t));
        }
    }
    out
}

/// Whether two files have the same bytes.
fn same_bytes(a: &Path, b: &Path) -> std::io::Result<bool> {
    use std::io::Read;
    let (ma, mb) = (std::fs::metadata(a)?, std::fs::metadata(b)?);
    if ma.len() != mb.len() {
        return Ok(false);
    }
    let (mut fa, mut fb) = (std::fs::File::open(a)?, std::fs::File::open(b)?);
    let (mut ba, mut bb) = (vec![0u8; 1 << 16], vec![0u8; 1 << 16]);
    loop {
        let n = fa.read(&mut ba)?;
        if n == 0 {
            return Ok(true);
        }
        fb.read_exact(&mut bb[..n])?;
        if ba[..n] != bb[..n] {
            return Ok(false);
        }
    }
}

/// Moves files (spec 3.2.4a): **copies** every one, **checks** each copy
/// byte for byte, and only then **deletes** the old files (and the folders
/// left empty below `prune`). A target that is there already with other
/// bytes stops the move; one with the same bytes counts as copied. If a
/// copy or check fails, nothing old is deleted – the files copied so far
/// stay in the new place too – and the error says so.
pub fn move_files(steps: &[Step], prune: &[PathBuf]) -> Result<MoveReport, MoveError> {
    let mut report = MoveReport::default();
    let fail = |error: String, copied| MoveError { error, copied };
    for (from, to) in steps {
        if to.exists() {
            match same_bytes(from, to) {
                Ok(true) => {}
                Ok(false) => {
                    return Err(fail(
                        format!("{} is there already (different)", to.display()),
                        report.files,
                    ));
                }
                Err(e) => return Err(fail(format!("{}: {e}", to.display()), report.files)),
            }
        } else {
            if let Some(dir) = to.parent() {
                std::fs::create_dir_all(dir)
                    .map_err(|e| fail(format!("{}: {e}", dir.display()), report.files))?;
            }
            std::fs::copy(from, to).map_err(|e| {
                fail(
                    format!("copying {} to {}: {e}", from.display(), to.display()),
                    report.files,
                )
            })?;
        }
        match same_bytes(from, to) {
            Ok(true) => {}
            Ok(false) => {
                return Err(fail(
                    format!("the copy {} differs", to.display()),
                    report.files,
                ));
            }
            Err(e) => {
                return Err(fail(
                    format!("checking {}: {e}", to.display()),
                    report.files,
                ));
            }
        }
        report.files += 1;
        report.bytes += std::fs::metadata(to).map(|m| m.len()).unwrap_or(0);
    }
    for (from, _) in steps {
        if let Err(e) = std::fs::remove_file(from)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            report.left.push(from.clone());
        }
    }
    for p in prune {
        remove_empty_dirs(p);
    }
    Ok(report)
}

/// Removes `dir` and the folders below it that are empty (bottom up).
pub fn remove_empty_dirs(dir: &Path) {
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            if e.path().is_dir() {
                remove_empty_dirs(&e.path());
            }
        }
    }
    let _ = std::fs::remove_dir(dir);
}

/// The steps that move the folder `from` (its [`SUBFOLDERS`]) to `to`
/// (the *OCW folder* setting's move, spec 3.2.4a).
pub fn relocation_steps(from: &UserDirs, to: &Path) -> Vec<Step> {
    let dest = UserDirs::at(to, Source::Pointer);
    let pairs = [
        (&from.config, &dest.config),
        (&from.activities, &dest.activities),
        (&from.routes, &dest.routes),
        (&from.workouts, &dest.workouts),
        (&from.profiles, &dest.profiles),
        (&from.studio, &dest.studio),
    ];
    pairs
        .into_iter()
        .filter(|(a, b)| a != b)
        .flat_map(|(a, b)| tree_steps(a, b))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_env(_: &str) -> Option<OsString> {
        None
    }

    fn scratch(name: &str) -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix(&format!("ocw-home-{name}-"))
            .tempdir()
            .unwrap()
    }

    #[test]
    fn the_default_is_home_ocw_with_the_layout() {
        let t = scratch("default");
        let sys = System::under(t.path());
        let d = UserDirs::resolve_with(&sys, &no_env).unwrap();
        assert_eq!(d.source, Source::Default);
        assert_eq!(d.root, t.path().join("OCW"));
        assert_eq!(d.config, t.path().join("OCW/config"));
        assert_eq!(d.activities, t.path().join("OCW/Activities"));
        assert_eq!(d.routes, t.path().join("OCW/Routes"));
        assert_eq!(d.workouts, t.path().join("OCW/Workouts"));
        assert_eq!(d.profiles, t.path().join("OCW/Profiles"));
        assert_eq!(d.studio, t.path().join("OCW/Studio"));
        assert_eq!(d.rides(), t.path().join("OCW/Profiles/rides"));
        assert_eq!(
            d.trusted_keys,
            t.path().join("OCW/config/trusted-keys.json")
        );
        // No home folder: none.
        let none = System {
            home: None,
            config: None,
            data: None,
        };
        assert_eq!(UserDirs::resolve_with(&none, &no_env), None);
    }

    /// The pointer file names another folder; written only when not the
    /// default; `OCW_HOME` wins over it.
    #[test]
    fn the_pointer_file_and_ocw_home() {
        let t = scratch("pointer");
        let sys = System::under(t.path());
        let elsewhere = t.path().join("Data drive/My OCW");
        write_pointer(&sys, &elsewhere).unwrap();
        let file = sys.pointer_file().unwrap();
        assert!(file.is_file());
        assert_eq!(file, t.path().join(".config/ocw/location"));
        let d = UserDirs::resolve_with(&sys, &no_env).unwrap();
        assert_eq!(
            (d.source, d.root.clone()),
            (Source::Pointer, elsewhere.clone())
        );
        assert_eq!(d.activities, elsewhere.join("Activities"));
        // `~/…` in the pointer (written by hand).
        std::fs::write(&file, "~/Rides OCW\n").unwrap();
        assert_eq!(
            UserDirs::resolve_with(&sys, &no_env).unwrap().root,
            t.path().join("Rides OCW")
        );
        // OCW_HOME wins.
        let env_root = t.path().join("kiosk");
        let env = |k: &str| (k == ENV_HOME).then(|| env_root.clone().into_os_string());
        let d = UserDirs::resolve_with(&sys, &env).unwrap();
        assert_eq!((d.source, d.root), (Source::Env, env_root.clone()));
        // Back to the default: the pointer goes.
        write_pointer(&sys, &t.path().join("OCW")).unwrap();
        assert!(!file.exists());
        assert_eq!(
            UserDirs::resolve_with(&sys, &no_env).unwrap().source,
            Source::Default
        );
        // Removing a pointer that is not there is fine.
        write_pointer(&sys, &t.path().join("OCW")).unwrap();
    }

    /// `OCW_CONFIG_DIR` overrides the config folder alone; the test
    /// scripts' `OCW_DATA_DIR` / `OCW_ACTIVITIES_DIR` their folders.
    #[test]
    fn the_test_overrides() {
        let t = scratch("overrides");
        let sys = System::under(t.path());
        let cfg = t.path().join("cfg");
        let data = t.path().join("data");
        let env = |k: &str| match k {
            ENV_CONFIG => Some(cfg.clone().into_os_string()),
            ENV_DATA => Some(data.clone().into_os_string()),
            _ => None,
        };
        let d = UserDirs::resolve_with(&sys, &env).unwrap();
        assert_eq!(d.config, cfg);
        assert_eq!(d.studio, cfg.join("studio"));
        assert_eq!(d.rides(), data.join("rides"));
        assert_eq!(d.routes, data.join("routes"));
        assert_eq!(d.autosave, data.join("studio/autosave"));
        // The rest stays in the folder.
        assert_eq!(d.activities, t.path().join("OCW/Activities"));
        let env = |k: &str| (k == ENV_ACTIVITIES).then(|| OsString::from("/srv/a"));
        assert_eq!(
            UserDirs::resolve_with(&sys, &env).unwrap().activities,
            PathBuf::from("/srv/a")
        );
        // An empty variable counts as not set.
        let env = |k: &str| (k == ENV_HOME).then(OsString::new);
        assert_eq!(
            UserDirs::resolve_with(&sys, &env).unwrap().source,
            Source::Default
        );
    }

    /// Data in the old places and no `~/OCW` yet: the old places stay in
    /// use until the move; each old place counts; *Never* is read from
    /// the old `ocw.toml`.
    #[test]
    fn old_places_are_used_until_the_move() {
        for (i, old) in [
            ".config/ocw/ocw.toml",
            ".local/share/ocw/rides/x.fit",
            "Activities/OCW/2026-11-18 Teide/OCW 2026-11-18 10-05 Teide.fit",
        ]
        .iter()
        .enumerate()
        {
            let t = scratch(&format!("legacy{i}"));
            let sys = System::under(t.path());
            let f = t.path().join(old);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(&f, "x = 1\n").unwrap();
            assert!(old_data_present(&sys), "{old}");
            let d = UserDirs::resolve_with(&sys, &no_env).unwrap();
            assert_eq!(d.source, Source::Legacy, "{old}");
            assert_eq!(d.config, t.path().join(".config/ocw"));
            assert_eq!(d.rides(), t.path().join(".local/share/ocw/rides"));
            assert_eq!(d.activities, t.path().join("Activities/OCW"));
            assert_eq!(d.root, t.path().join("OCW"));
            assert!(d.move_pending(&sys));
            // Once ~/OCW is there, it is used.
            std::fs::create_dir_all(t.path().join("OCW/config")).unwrap();
            assert_eq!(
                UserDirs::resolve_with(&sys, &no_env).unwrap().source,
                Source::Default
            );
        }
        // Only the world cache, the pointer or the signing keys: nothing to move.
        let t = scratch("cache-only");
        let sys = System::under(t.path());
        std::fs::create_dir_all(t.path().join(".local/share/ocw/worlds")).unwrap();
        std::fs::create_dir_all(t.path().join(".config/ocw/keys")).unwrap();
        assert!(!old_data_present(&sys));
        // A custom activities folder of the old setting, and *Never*.
        let t = scratch("never");
        let sys = System::under(t.path());
        std::fs::create_dir_all(t.path().join(".config/ocw")).unwrap();
        std::fs::write(
            t.path().join(".config/ocw/ocw.toml"),
            "[settings.activities]\nfolder = \"~/My rides\"\n\n[files]\nmigrate = \"never\"\n",
        )
        .unwrap();
        let d = UserDirs::resolve_with(&sys, &no_env).unwrap();
        assert_eq!(d.activities, t.path().join("My rides"));
        assert!(sys.move_declined());
        assert!(!d.move_pending(&sys));
    }

    /// The move: copy, check, delete; a failure part way keeps both.
    #[test]
    fn a_move_copies_checks_and_deletes() {
        let t = scratch("move");
        let sys = System::under(t.path());
        let from = UserDirs::at(&t.path().join("OCW"), Source::Default);
        std::fs::create_dir_all(from.config.clone()).unwrap();
        std::fs::write(from.config.join("ocw.toml"), "[settings]\n").unwrap();
        let ride = from.activities.join("2026-12-09_10-05_Loop");
        std::fs::create_dir_all(ride.join("media")).unwrap();
        std::fs::write(ride.join("2026-12-09_10-05_Loop.fit"), [1u8; 100_000]).unwrap();
        std::fs::write(ride.join("media/a.jpg"), b"jpg").unwrap();
        std::fs::create_dir_all(&from.routes).unwrap();
        std::fs::write(from.routes.join("r.gpx"), b"<gpx/>").unwrap();
        let to = t.path().join("Elsewhere/OCW");
        let steps = relocation_steps(&from, &to);
        assert_eq!(steps.len(), 4);
        let r = move_files(&steps, std::slice::from_ref(&from.root)).unwrap();
        assert_eq!(r.files, 4);
        assert_eq!(r.bytes, 100_000 + 3 + 6 + 11);
        assert!(r.left.is_empty());
        assert!(
            to.join("Activities/2026-12-09_10-05_Loop/media/a.jpg")
                .is_file()
        );
        assert_eq!(
            std::fs::read(to.join("Activities/2026-12-09_10-05_Loop/2026-12-09_10-05_Loop.fit"))
                .unwrap()
                .len(),
            100_000
        );
        assert!(!from.root.exists(), "the old folder is gone");
        write_pointer(&sys, &to).unwrap();
        assert_eq!(UserDirs::resolve_with(&sys, &no_env).unwrap().root, to);
    }

    #[test]
    fn a_move_that_fails_part_way_keeps_both() {
        let t = scratch("fail");
        let from = UserDirs::at(&t.path().join("OCW"), Source::Default);
        std::fs::create_dir_all(&from.config).unwrap();
        std::fs::write(from.config.join("a.toml"), b"a").unwrap();
        std::fs::write(from.config.join("b.toml"), b"b").unwrap();
        std::fs::write(from.config.join("c.toml"), b"c").unwrap();
        let to = t.path().join("New");
        // The new place has another b.toml: the move stops there.
        std::fs::create_dir_all(to.join("config")).unwrap();
        std::fs::write(to.join("config/b.toml"), b"other").unwrap();
        let steps = relocation_steps(&from, &to);
        let e = move_files(&steps, std::slice::from_ref(&from.root)).unwrap_err();
        assert_eq!(e.copied, 1);
        assert!(e.to_string().contains("b.toml is there already"), "{e}");
        assert!(e.to_string().contains("still in its old place"), "{e}");
        for f in ["a.toml", "b.toml", "c.toml"] {
            assert!(from.config.join(f).is_file(), "{f} kept");
        }
        assert!(to.join("config/a.toml").is_file(), "the copy stays");
        // A source that cannot be read (gone meanwhile): stops, keeps both.
        let steps = vec![(t.path().join("missing"), to.join("missing"))];
        assert!(move_files(&steps, &[]).is_err());
        // The same bytes there already count as copied.
        std::fs::write(to.join("config/b.toml"), b"b").unwrap();
        let r = move_files(
            &relocation_steps(&from, &to),
            std::slice::from_ref(&from.root),
        )
        .unwrap();
        assert_eq!(r.files, 3);
        assert!(!from.root.exists());
    }

    #[test]
    fn the_folder_as_shown() {
        let h = PathBuf::from("/home/ada");
        assert_eq!(display(&h.join("OCW"), Some(&h)), "~/OCW");
        assert_eq!(display(&h.join("a/b"), Some(&h)), "~/a/b");
        assert_eq!(display(Path::new("/srv/ocw"), Some(&h)), "/srv/ocw");
        assert_eq!(expand("~/x", Some(&h)), Some(h.join("x")));
        assert_eq!(expand(" \"/srv\" ", Some(&h)), Some(PathBuf::from("/srv")));
        assert_eq!(expand("", Some(&h)), None);
    }

    fn touch(p: &Path) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, p.file_name().unwrap().as_encoded_bytes()).unwrap();
    }

    /// The first-start move's plan of the old config and data folders: the
    /// user's files to their new places, the system's stay.
    #[test]
    fn the_old_places_files_go_to_their_new_folders() {
        let t = scratch("plan");
        let h = t.path();
        let sys = System::under(h);
        for f in [
            ".config/ocw/ocw.toml",
            ".config/ocw/secrets.toml",
            ".config/ocw/settings.toml.bak",
            ".config/ocw/location",
            ".config/ocw/keys/world.key",
            ".config/ocw/fonts/brand.otf",
            ".config/ocw/trusted-roots/r.json",
            ".config/ocw/studio/planner.json",
            ".local/share/ocw/rides/2026-11-18_10-05-00.fit",
            ".local/share/ocw/rides/2026-11-18_10-05-00.toml",
            ".local/share/ocw/ghosts/loop.ghost",
            ".local/share/ocw/camera-paths/a.toml",
            ".local/share/ocw/workshop.toml",
            ".local/share/ocw/hearts-ledger.jsonl",
            ".local/share/ocw/training/workshop.toml",
            ".local/share/ocw/history/Ada Rider.json",
            ".local/share/ocw/routes/my.gpx",
            ".local/share/ocw/workouts/w.zwo",
            ".local/share/ocw/studio/autosave/w.json",
            ".local/share/ocw/trusted-keys.json",
            ".local/share/ocw/worlds/x.ocwpkg",
            ".local/share/ocw/reports/vr.jsonl",
        ] {
            touch(&h.join(f));
        }
        let dest = UserDirs::at(&h.join("OCW"), Source::Default);
        let steps = old_place_steps(&sys, &dest);
        let rel = |p: &Path| {
            p.strip_prefix(h)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        };
        let mut got: Vec<(String, String)> = steps.iter().map(|(a, b)| (rel(a), rel(b))).collect();
        got.sort();
        let mut want: Vec<(String, String)> = [
            (".config/ocw/fonts/brand.otf", "OCW/config/fonts/brand.otf"),
            (".config/ocw/ocw.toml", "OCW/config/ocw.toml"),
            (".config/ocw/secrets.toml", "OCW/config/secrets.toml"),
            (
                ".config/ocw/settings.toml.bak",
                "OCW/config/settings.toml.bak",
            ),
            (".config/ocw/studio/planner.json", "OCW/Studio/planner.json"),
            (
                ".config/ocw/trusted-roots/r.json",
                "OCW/config/trusted-roots/r.json",
            ),
            (
                ".local/share/ocw/camera-paths/a.toml",
                "OCW/Profiles/camera-paths/a.toml",
            ),
            (
                ".local/share/ocw/ghosts/loop.ghost",
                "OCW/Profiles/ghosts/loop.ghost",
            ),
            (
                ".local/share/ocw/hearts-ledger.jsonl",
                "OCW/Profiles/hearts-ledger.jsonl",
            ),
            (
                ".local/share/ocw/history/Ada Rider.json",
                "OCW/Profiles/history/Ada Rider.json",
            ),
            (
                ".local/share/ocw/rides/2026-11-18_10-05-00.fit",
                "OCW/Profiles/rides/2026-11-18_10-05-00.fit",
            ),
            (
                ".local/share/ocw/rides/2026-11-18_10-05-00.toml",
                "OCW/Profiles/rides/2026-11-18_10-05-00.toml",
            ),
            (".local/share/ocw/routes/my.gpx", "OCW/Routes/my.gpx"),
            (
                ".local/share/ocw/studio/autosave/w.json",
                "OCW/Studio/autosave/w.json",
            ),
            (
                ".local/share/ocw/training/workshop.toml",
                "OCW/Profiles/training/workshop.toml",
            ),
            (
                ".local/share/ocw/trusted-keys.json",
                "OCW/config/trusted-keys.json",
            ),
            (".local/share/ocw/workouts/w.zwo", "OCW/Workouts/w.zwo"),
            (
                ".local/share/ocw/workshop.toml",
                "OCW/Profiles/workshop.toml",
            ),
        ]
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect();
        want.sort();
        assert_eq!(got, want);
        // After the move the new layout finds them, the system's files stay.
        move_files(&steps, &old_place_folders(&sys)).unwrap();
        let d = UserDirs::resolve_with(&sys, &no_env).unwrap();
        assert_eq!(d.source, Source::Default);
        assert!(d.rides().join("2026-11-18_10-05-00.fit").is_file());
        // The training history next to the ride records (the desktop
        // reads it from `rides/../history`).
        assert!(
            d.rides()
                .parent()
                .unwrap()
                .join("history/Ada Rider.json")
                .is_file()
        );
        assert!(d.trusted_keys.is_file());
        assert!(h.join(".local/share/ocw/worlds/x.ocwpkg").is_file());
        assert!(h.join(".config/ocw/keys/world.key").is_file());
        assert!(h.join(".config/ocw/location").is_file());
        assert!(!h.join(".local/share/ocw/rides").exists());
        assert!(!h.join(".config/ocw/studio").exists());
        assert!(!old_data_present(&sys));
    }

    /// macOS keeps config and data in one folder: each entry moves once,
    /// the world cache stays.
    #[test]
    fn one_old_folder_for_config_and_data() {
        let t = scratch("mac");
        let h = t.path();
        let shared = h.join("Library/Application Support/ocw");
        let sys = System {
            home: Some(h.to_path_buf()),
            config: Some(shared.clone()),
            data: Some(shared.clone()),
        };
        for f in [
            "ocw.toml",
            "workshop.toml",
            "rides/a.fit",
            "worlds/w.ocwpkg",
            "studio/planner.json",
        ] {
            touch(&shared.join(f));
        }
        let dest = UserDirs::at(&h.join("OCW"), Source::Default);
        let steps = old_place_steps(&sys, &dest);
        let to: Vec<PathBuf> = steps.iter().map(|(_, b)| b.clone()).collect();
        assert_eq!(steps.len(), 4, "{to:?}");
        assert!(to.contains(&dest.config.join("ocw.toml")));
        assert!(to.contains(&dest.profiles.join("workshop.toml")));
        assert!(to.contains(&dest.rides().join("a.fit")));
        assert!(to.contains(&dest.studio.join("planner.json")));
    }
}
