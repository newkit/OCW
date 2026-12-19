//! Which OpenXR runtime the desktop app starts (spec 14 Phase 11, 11E
//! Q18 (b)): the setting `vr.runtime` (`--vr-runtime`) – `system` (the
//! OpenXR loader's active runtime), `wivrn`, `monado`, or the path of a
//! runtime manifest (`openxr_*.json`).
//!
//! The app never changes the system's active runtime: it sets
//! `XR_RUNTIME_JSON` for its own process only, before the OpenXR instance
//! is created. An `XR_RUNTIME_JSON` already in the environment wins over
//! the setting (`scripts/vr-wivrn.sh run` exports one).
//!
//! Pure: the environment and the file tree come in through [`Probe`], so
//! the search runs over a fake tree in the tests.

use std::fmt;
use std::path::{Path, PathBuf};

/// The loader's variable naming the runtime manifest.
pub const ENV: &str = "XR_RUNTIME_JSON";

/// WiVRn's Flatpak (Flathub).
pub const WIVRN_FLATPAK: &str = "io.github.wivrn.wivrn";

/// The words of `vr.runtime` (anything else is a manifest path).
pub const CHOICES: [&str; 3] = ["system", "wivrn", "monado"];

/// What `vr.runtime` asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuntimeChoice {
    /// The OpenXR loader's active runtime (the default).
    System,
    /// WiVRn (Linux to a Meta Quest): its Flatpak or a distro install.
    Wivrn,
    /// Monado (Linux).
    Monado,
    /// A runtime manifest (`~/` = the home folder).
    Manifest(String),
}

impl RuntimeChoice {
    /// The setting's value: the words in any case, empty = `system`.
    pub fn parse(value: &str) -> Self {
        let v = value.trim();
        match v.to_ascii_lowercase().as_str() {
            "" | "system" | "default" => Self::System,
            "wivrn" => Self::Wivrn,
            "monado" => Self::Monado,
            _ => Self::Manifest(v.to_string()),
        }
    }

    /// Its name in messages.
    pub fn name(&self) -> &str {
        match self {
            Self::System => "system",
            Self::Wivrn => "wivrn",
            Self::Monado => "monado",
            Self::Manifest(p) => p,
        }
    }
}

/// The operating system (WiVRn and Monado are Linux runtimes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    Linux,
    Windows,
    MacOs,
    Other,
}

impl Os {
    /// The one this is built for.
    pub const fn current() -> Self {
        if cfg!(target_os = "linux") {
            Self::Linux
        } else if cfg!(target_os = "windows") {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::MacOs
        } else {
            Self::Other
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Linux => "Linux",
            Self::Windows => "Windows",
            Self::MacOs => "macOS",
            Self::Other => "this system",
        }
    }
}

/// The environment and the file tree the search looks at.
pub struct Probe<'a> {
    /// An environment variable (`None`: unset).
    pub env: &'a dyn Fn(&str) -> Option<String>,
    /// Whether a file exists.
    pub exists: &'a dyn Fn(&Path) -> bool,
    pub os: Os,
}

/// What the OpenXR start does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolved {
    /// Leave the loader alone: its active runtime.
    System,
    /// `XR_RUNTIME_JSON` is set already: it wins (nothing to set).
    FromEnv(PathBuf),
    /// Set `XR_RUNTIME_JSON` to this manifest for this process.
    Use(PathBuf),
}

/// Why the chosen runtime cannot be used (VR stays off, the app runs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuntimeError {
    /// WiVRn or Monado is not installed: where it was looked for.
    NotFound {
        runtime: &'static str,
        searched: Vec<PathBuf>,
    },
    /// WiVRn / Monado asked for on Windows or macOS.
    LinuxOnly { runtime: &'static str, os: Os },
    /// The manifest path names no file.
    NoManifest(PathBuf),
}

impl fmt::Display for RuntimeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound { runtime, searched } => {
                let list: Vec<String> = searched.iter().map(|p| p.display().to_string()).collect();
                let (name, install) = match *runtime {
                    "wivrn" => (
                        "WiVRn",
                        "install it with `make deps-vr-wivrn` (the Flatpak io.github.wivrn.wivrn for your user, no root)",
                    ),
                    _ => (
                        "Monado",
                        "install it (Debian / Ubuntu: `apt install monado-service`, Fedora: `dnf install monado`)",
                    ),
                };
                write!(
                    f,
                    "vr.runtime = {runtime}: {name} is not installed (no runtime manifest in {}); {install}, or set vr.runtime to system or to the path of a runtime manifest",
                    list.join(", ")
                )
            }
            Self::LinuxOnly { runtime, os } => write!(
                f,
                "vr.runtime = {runtime}: that runtime is Linux only (this is {}); use system, or the path of a runtime manifest (openxr_*.json)",
                os.name()
            ),
            Self::NoManifest(p) => write!(
                f,
                "vr.runtime: no runtime manifest at {} (the setting takes system, wivrn, monado or the path of an openxr_*.json)",
                p.display()
            ),
        }
    }
}

impl std::error::Error for RuntimeError {}

/// The home folder (`HOME`, on Windows `USERPROFILE`).
fn home(probe: &Probe) -> Option<PathBuf> {
    let var = |k: &str| (probe.env)(k).filter(|v| !v.is_empty());
    match probe.os {
        Os::Windows => var("USERPROFILE").or_else(|| var("HOME")),
        _ => var("HOME"),
    }
    .map(PathBuf::from)
}

/// The manifests looked for, in order (the way `scripts/vr-wivrn.sh`'s
/// `find_wivrn` looks for WiVRn's).
pub fn candidates(choice: &RuntimeChoice, probe: &Probe) -> Vec<PathBuf> {
    let home = home(probe);
    let file = match choice {
        RuntimeChoice::Wivrn => "openxr_wivrn.json",
        RuntimeChoice::Monado => "openxr_monado.json",
        _ => return Vec::new(),
    };
    let mut out = Vec::new();
    if *choice == RuntimeChoice::Wivrn {
        // The Flatpak's stable path (`current/active` follows updates):
        // the user's install, then the system's.
        let flatpak = |root: PathBuf| {
            root.join("app")
                .join(WIVRN_FLATPAK)
                .join("current/active/files/share/openxr/1")
                .join(file)
        };
        if let Some(dir) = (probe.env)("FLATPAK_USER_DIR").filter(|v| !v.is_empty()) {
            out.push(flatpak(PathBuf::from(dir)));
        }
        if let Some(h) = &home {
            out.push(flatpak(h.join(".local/share/flatpak")));
        }
        out.push(flatpak(PathBuf::from("/var/lib/flatpak")));
    }
    // A distro or own install.
    out.push(Path::new("/usr/share/openxr/1").join(file));
    out.push(Path::new("/usr/local/share/openxr/1").join(file));
    if let Some(h) = &home {
        out.push(h.join(".local/share/openxr/1").join(file));
    }
    out.dedup();
    out
}

/// The manifest path with `~/` (or `~\`) expanded.
fn expand(path: &str, probe: &Probe) -> PathBuf {
    let rest = match path {
        "~" => Some(""),
        _ => path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\")),
    };
    match (rest, home(probe)) {
        (Some(""), Some(h)) => h,
        (Some(rest), Some(h)) => h.join(rest),
        _ => PathBuf::from(path),
    }
}

/// What the OpenXR start uses for `choice`.
pub fn resolve(choice: &RuntimeChoice, probe: &Probe) -> Result<Resolved, RuntimeError> {
    if let Some(v) = (probe.env)(ENV).filter(|v| !v.trim().is_empty()) {
        return Ok(Resolved::FromEnv(PathBuf::from(v)));
    }
    match choice {
        RuntimeChoice::System => Ok(Resolved::System),
        RuntimeChoice::Manifest(p) => {
            let path = expand(p, probe);
            if (probe.exists)(&path) {
                Ok(Resolved::Use(path))
            } else {
                Err(RuntimeError::NoManifest(path))
            }
        }
        RuntimeChoice::Wivrn | RuntimeChoice::Monado => {
            let runtime = if *choice == RuntimeChoice::Wivrn {
                "wivrn"
            } else {
                "monado"
            };
            if probe.os != Os::Linux {
                return Err(RuntimeError::LinuxOnly {
                    runtime,
                    os: probe.os,
                });
            }
            let searched = candidates(choice, probe);
            match searched.iter().find(|p| (probe.exists)(p)) {
                Some(p) => Ok(Resolved::Use(p.clone())),
                None => Err(RuntimeError::NotFound { runtime, searched }),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};

    struct Fake {
        env: HashMap<&'static str, String>,
        files: HashSet<PathBuf>,
        os: Os,
    }

    impl Fake {
        fn linux() -> Self {
            Self {
                env: HashMap::from([("HOME", "/home/ada".to_string())]),
                files: HashSet::new(),
                os: Os::Linux,
            }
        }
        fn file(mut self, p: &str) -> Self {
            self.files.insert(PathBuf::from(p));
            self
        }
        fn resolve(&self, value: &str) -> Result<Resolved, RuntimeError> {
            let env = |k: &str| self.env.get(k).cloned();
            let exists = |p: &Path| self.files.contains(p);
            resolve(
                &RuntimeChoice::parse(value),
                &Probe {
                    env: &env,
                    exists: &exists,
                    os: self.os,
                },
            )
        }
    }

    const USER_FLATPAK: &str = "/home/ada/.local/share/flatpak/app/io.github.wivrn.wivrn/current/active/files/share/openxr/1/openxr_wivrn.json";
    const SYSTEM_FLATPAK: &str = "/var/lib/flatpak/app/io.github.wivrn.wivrn/current/active/files/share/openxr/1/openxr_wivrn.json";
    const DISTRO_WIVRN: &str = "/usr/share/openxr/1/openxr_wivrn.json";

    fn used(p: &str) -> Result<Resolved, RuntimeError> {
        Ok(Resolved::Use(PathBuf::from(p)))
    }

    #[test]
    fn the_words_parse_and_anything_else_is_a_path() {
        assert_eq!(RuntimeChoice::parse(""), RuntimeChoice::System);
        assert_eq!(RuntimeChoice::parse(" System "), RuntimeChoice::System);
        assert_eq!(RuntimeChoice::parse("WiVRn"), RuntimeChoice::Wivrn);
        assert_eq!(RuntimeChoice::parse("monado"), RuntimeChoice::Monado);
        assert_eq!(
            RuntimeChoice::parse("~/xr/openxr_x.json"),
            RuntimeChoice::Manifest("~/xr/openxr_x.json".into())
        );
    }

    #[test]
    fn system_leaves_the_loader_alone() {
        assert_eq!(Fake::linux().resolve("system"), Ok(Resolved::System));
        let mut win = Fake::linux();
        win.os = Os::Windows;
        assert_eq!(win.resolve("system"), Ok(Resolved::System));
    }

    #[test]
    fn wivrn_prefers_the_user_flatpak_then_the_system_flatpak_then_a_distro_install() {
        let all = Fake::linux()
            .file(USER_FLATPAK)
            .file(SYSTEM_FLATPAK)
            .file(DISTRO_WIVRN);
        assert_eq!(all.resolve("wivrn"), used(USER_FLATPAK));
        let sys = Fake::linux().file(SYSTEM_FLATPAK).file(DISTRO_WIVRN);
        assert_eq!(sys.resolve("wivrn"), used(SYSTEM_FLATPAK));
        assert_eq!(
            Fake::linux().file(DISTRO_WIVRN).resolve("wivrn"),
            used(DISTRO_WIVRN)
        );
        assert_eq!(
            Fake::linux()
                .file("/home/ada/.local/share/openxr/1/openxr_wivrn.json")
                .resolve("wivrn"),
            used("/home/ada/.local/share/openxr/1/openxr_wivrn.json")
        );
    }

    #[test]
    fn wivrn_follows_flatpak_user_dir() {
        let mut f = Fake::linux().file(
            "/data/fp/app/io.github.wivrn.wivrn/current/active/files/share/openxr/1/openxr_wivrn.json",
        );
        f.env.insert("FLATPAK_USER_DIR", "/data/fp".into());
        assert_eq!(
            f.resolve("wivrn"),
            used(
                "/data/fp/app/io.github.wivrn.wivrn/current/active/files/share/openxr/1/openxr_wivrn.json"
            )
        );
    }

    #[test]
    fn monado_is_found_in_the_usual_places() {
        let f = Fake::linux().file("/usr/local/share/openxr/1/openxr_monado.json");
        assert_eq!(
            f.resolve("monado"),
            used("/usr/local/share/openxr/1/openxr_monado.json")
        );
        let f = Fake::linux()
            .file("/usr/share/openxr/1/openxr_monado.json")
            .file("/home/ada/.local/share/openxr/1/openxr_monado.json");
        assert_eq!(
            f.resolve("monado"),
            used("/usr/share/openxr/1/openxr_monado.json")
        );
        // WiVRn's manifest is not Monado's.
        assert!(Fake::linux().file(DISTRO_WIVRN).resolve("monado").is_err());
    }

    #[test]
    fn a_manifest_path_works_everywhere_with_the_home_expanded() {
        let f = Fake::linux().file("/home/ada/xr/openxr_x.json");
        assert_eq!(
            f.resolve("~/xr/openxr_x.json"),
            used("/home/ada/xr/openxr_x.json")
        );
        assert_eq!(
            f.resolve("/home/ada/xr/openxr_x.json"),
            used("/home/ada/xr/openxr_x.json")
        );
        let mut win = Fake::linux().file("C:\\Users\\ada/xr.json");
        win.os = Os::Windows;
        win.env.insert("USERPROFILE", "C:\\Users\\ada".into());
        assert_eq!(win.resolve("~/xr.json"), used("C:\\Users\\ada/xr.json"));
        let mut mac = Fake::linux().file("/opt/xr/openxr_x.json");
        mac.os = Os::MacOs;
        assert_eq!(
            mac.resolve("/opt/xr/openxr_x.json"),
            used("/opt/xr/openxr_x.json")
        );
    }

    #[test]
    fn the_environment_wins_over_the_setting() {
        let mut f = Fake::linux().file(USER_FLATPAK);
        f.env.insert(ENV, "/opt/other/openxr_other.json".into());
        for v in ["system", "wivrn", "monado", "/nowhere.json"] {
            assert_eq!(
                f.resolve(v),
                Ok(Resolved::FromEnv("/opt/other/openxr_other.json".into())),
                "{v}"
            );
        }
        // An empty variable is unset.
        f.env.insert(ENV, String::new());
        assert_eq!(f.resolve("wivrn"), used(USER_FLATPAK));
    }

    #[test]
    fn not_found_names_what_was_searched_and_how_to_install_it() {
        let e = Fake::linux().resolve("wivrn").unwrap_err();
        let RuntimeError::NotFound { searched, .. } = &e else {
            panic!("{e:?}");
        };
        assert_eq!(searched[0], PathBuf::from(USER_FLATPAK));
        assert!(searched.contains(&PathBuf::from(SYSTEM_FLATPAK)));
        assert!(searched.contains(&PathBuf::from(DISTRO_WIVRN)));
        // Windows joins the fake Linux paths with `\`: compare with `/`.
        let msg = e.to_string().replace('\\', "/");
        assert!(msg.contains("make deps-vr-wivrn"), "{msg}");
        assert!(msg.contains(USER_FLATPAK), "{msg}");
        assert!(msg.contains(DISTRO_WIVRN), "{msg}");
        let msg = Fake::linux()
            .resolve("monado")
            .unwrap_err()
            .to_string()
            .replace('\\', "/");
        assert!(msg.contains("Monado is not installed"), "{msg}");
        assert!(
            msg.contains("/usr/share/openxr/1/openxr_monado.json"),
            "{msg}"
        );
        let e = Fake::linux().resolve("/home/ada/none.json").unwrap_err();
        assert_eq!(e, RuntimeError::NoManifest("/home/ada/none.json".into()));
        assert!(e.to_string().contains("/home/ada/none.json"));
    }

    #[test]
    fn wivrn_and_monado_are_linux_only() {
        for os in [Os::Windows, Os::MacOs] {
            let mut f = Fake::linux().file(DISTRO_WIVRN);
            f.os = os;
            for v in ["wivrn", "monado"] {
                let e = f.resolve(v).unwrap_err();
                assert!(matches!(e, RuntimeError::LinuxOnly { .. }), "{e:?}");
                assert!(e.to_string().contains("Linux only"), "{e}");
            }
        }
    }
}
