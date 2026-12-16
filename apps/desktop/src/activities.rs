//! The activities of the OCW folder (spec 3.2.4a): `~/OCW/Activities/`,
//! one folder per ride, named by the shared rules of [`ocw_client::files`]
//! (`YYYY-MM-DD_HH-MM_<route or freeride>`, the same on every system):
//!
//! ```text
//! ~/OCW/Activities/2026-12-09_10-05_San-Andres-Chamorga/
//!     2026-12-09_10-05_San-Andres-Chamorga.fit
//!     media/      photos, screenshots and videos of that ride
//! ```
//!
//! - **The session's folder** ([`SessionFolder`], kept by
//!   [`session_folder`]): screenshots, photos and videos taken outside a
//!   Strava recording go to `media/` of the session's folder – named at the
//!   ride's start (a new one when the ride changes to another route or to
//!   free ride), made when the first file is saved there (the
//!   [`PhotoFolder`] resource).
//! - **A Strava (S … S) recording** ([`RecordingDir`]) gets a folder of its
//!   own, named when it starts: its FIT file there, the ride
//!   photographer's photos while it runs in its `media/`.
//!
//! The internal record in `Profiles/rides/strava/` stays as the history's
//! and the API sync's record; its sidecar keeps the path of the folder's
//! FIT file (`RideMeta::folder`) for the simple upload, which opens that
//! folder.
//!
//! Where `Activities/` is comes from `ocw_worldstore::home` (the OCW
//! folder, `files.home`; `OCW_ACTIVITIES_DIR` in test runs, and the unit
//! tests never use the home folder). Before the first-start move the old
//! activities folder is used (`~/Activities/OCW`, [`crate::home`]).
//!
//! The folder picker ([`choose`]: `zenity` or `kdialog` on Linux,
//! PowerShell's folder dialog on Windows, `osascript` on macOS, on a
//! thread; without one – and in test runs – the console opens with `set
//! KEY ` to type the path) serves the *OCW folder* row.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use bevy::prelude::*;
use ocw_client::files;
use ocw_render::console::ConsoleState;
use ocw_render::stamp::PhotoFolder;

use crate::strava::manual::{OpenCmd, Os};

/// Test runs set this for the activities (never the real home).
pub const ENV_DIR: &str = ocw_worldstore::home::ENV_ACTIVITIES;

/// The activities folder and its name in the HUD ("OCW/Activities").
#[derive(Resource, Debug, Clone, PartialEq, Eq)]
pub struct ActivitiesFolder {
    pub dir: PathBuf,
    pub label: String,
}

/// The folder's name in the HUD: below the home folder its path from
/// there ("OCW/Activities"), else as `folder_label` gives it.
pub fn label(dir: &Path, home: Option<&Path>) -> String {
    if let Some(h) = home
        && let Ok(rest) = dir.strip_prefix(h)
        && rest.components().next().is_some()
    {
        let parts: Vec<String> = rest
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect();
        let full = parts.join("/");
        if full.chars().count() <= ocw_render::photo_preview::MAX_LABEL {
            return full;
        }
    }
    ocw_render::photo_preview::folder_label(dir, None, home)
}

/// The activities folder on this machine (the OCW folder's
/// `Activities/`). `OCW_ACTIVITIES_DIR` when set; unit tests never get
/// the home folder.
pub fn activities_folder() -> Option<ActivitiesFolder> {
    let test_label = format!(
        "{}/{}",
        ocw_worldstore::home::FOLDER,
        ocw_worldstore::home::ACTIVITIES
    );
    if let Some(d) = std::env::var_os(ENV_DIR).filter(|d| !d.is_empty()) {
        return Some(ActivitiesFolder {
            dir: PathBuf::from(d),
            label: test_label,
        });
    }
    if cfg!(test) {
        return Some(ActivitiesFolder {
            dir: std::env::temp_dir()
                .join(format!("ocw-test-home-{}", std::process::id()))
                .join(ocw_worldstore::home::FOLDER)
                .join(ocw_worldstore::home::ACTIVITIES),
            label: test_label,
        });
    }
    let dir = ocw_worldstore::home::UserDirs::resolve()?.activities;
    let l = label(&dir, dirs::home_dir().as_deref());
    Some(ActivitiesFolder { dir, label: l })
}

/// The names of the folders in `root` (for [`files::unique`]).
fn names_in(root: &Path) -> Vec<String> {
    std::fs::read_dir(root)
        .map(|r| {
            r.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default()
}

/// The session's folder: its name in the activities folder and the ride
/// it was named for (`None`: free ride).
#[derive(Resource, Debug, Clone, PartialEq, Eq)]
pub struct SessionFolder {
    pub name: String,
    pub route: Option<String>,
}

impl SessionFolder {
    /// A new session at `unix_s` for `route` (a free name in `root`).
    pub fn new(root: &ActivitiesFolder, unix_s: i64, offset_s: i32, route: Option<&str>) -> Self {
        let base = files::activity_name_at(unix_s, offset_s, route);
        Self {
            name: files::unique(&base, &names_in(&root.dir)),
            route: route.map(str::to_string),
        }
    }

    /// Where its photos, screenshots and videos go: `<name>/media/`.
    pub fn media(&self, root: &ActivitiesFolder) -> PhotoFolder {
        PhotoFolder {
            dir: root.dir.join(&self.name).join(files::MEDIA),
            label: format!("{}/{}/{}", root.label, self.name, files::MEDIA),
        }
    }
}

/// The ride the app shows now: `Some(None)` free ride, `Some(Some(route))`
/// a route, `None`: no ride yet (the client has no rider).
fn current_ride(world: &World) -> Option<Option<String>> {
    let c = &world.get_resource::<crate::connection::ClientState>()?.0;
    c.rider_id()?;
    Some((!c.is_free_ride()).then(|| c.course_name().to_string()))
}

/// Keeps the session's folder and the [`PhotoFolder`] on its `media/`: a
/// new session when the ride changes to another route (or free ride),
/// another activities folder follows at once.
pub fn session_folder(world: &mut World) {
    let Some(root) = world.get_resource::<ActivitiesFolder>().cloned() else {
        return;
    };
    let ride = current_ride(world);
    let session = world.get_resource::<SessionFolder>().cloned();
    let renew = match (&session, &ride) {
        (None, _) => true,
        (Some(s), Some(r)) => s.route != *r,
        (Some(_), None) => false,
    };
    let session = if renew {
        let unix_s = crate::recording::unix_now();
        let offset = world_offset(world, unix_s);
        let s = SessionFolder::new(&root, unix_s, offset, ride.flatten().as_deref());
        world.insert_resource(s.clone());
        s
    } else {
        session.expect("kept")
    };
    let f = session.media(&root);
    if world.get_resource::<PhotoFolder>() != Some(&f) {
        world.insert_resource(f);
    }
}

/// A running recording's folder: where it is and its files' names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordingDir {
    pub dir: PathBuf,
    /// The folder's name and its files' stem (`2026-12-09_10-05_Loop`).
    pub name: String,
    /// Photos written so far.
    pub photos: usize,
    /// As the HUD names it: `OCW/Activities/2026-12-09_10-05_Loop`.
    pub label: String,
}

impl RecordingDir {
    /// Makes the recording's folder in `root` (the first free name).
    pub fn create(
        root: &ActivitiesFolder,
        start_unix_s: i64,
        offset_s: i32,
        route: Option<&str>,
    ) -> Result<Self, String> {
        let base = files::activity_name_at(start_unix_s, offset_s, route);
        let name = files::unique(&base, &names_in(&root.dir));
        let dir = root.dir.join(&name);
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        Ok(Self {
            label: format!("{}/{name}", root.label),
            dir,
            name,
            photos: 0,
        })
    }

    /// The FIT file's path.
    pub fn fit_path(&self) -> PathBuf {
        self.dir.join(files::fit_name(&self.name))
    }

    /// The next photo's path (counted), in `media/` (made).
    pub fn next_photo(&mut self) -> PathBuf {
        self.photos += 1;
        let media = self.dir.join(files::MEDIA);
        let _ = std::fs::create_dir_all(&media);
        media.join(files::photo_name(&self.name, self.photos))
    }

    /// Writes the recording's FIT file; returns its path.
    pub fn write_fit(&self, bytes: &[u8]) -> Result<PathBuf, String> {
        let path = self.fit_path();
        let tmp = path.with_extension("fit.part");
        std::fs::write(&tmp, bytes).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, &path).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(path)
    }

    /// A recording that was not saved (too short): its folder goes if
    /// nothing is in it (photos are kept).
    pub fn discard(&self) {
        let _ = std::fs::remove_dir(self.dir.join(files::MEDIA));
        let _ = std::fs::remove_dir(&self.dir);
    }
}

/// The world's UTC offset at `unix_s` (the place's time zone), else this
/// machine's.
pub fn world_offset(world: &World, unix_s: i64) -> i32 {
    world
        .get_resource::<ocw_ui::timemachine::WorldPlace>()
        .map(|p| p.zone.offset_s(unix_s * 1000))
        .unwrap_or_else(|| ocw_render::media::local_offset_s(unix_s))
}

/// The route a recording starting now is named after (`None`: free ride)
/// and the world's UTC offset at `unix_s`.
pub fn route_and_offset(world: &World, unix_s: i64) -> (Option<String>, i32) {
    let route = match current_ride(world) {
        Some(r) => r,
        None => world
            .get_resource::<crate::connection::ClientState>()
            .and_then(|c| (!c.0.is_free_ride()).then(|| c.0.course_name().to_string())),
    };
    (route, world_offset(world, unix_s))
}

/// The system's folder pickers to try, in order (each prints the chosen
/// folder; nothing when cancelled).
pub fn picker_commands(os: Os, title: &str) -> Vec<OpenCmd> {
    match os {
        Os::Linux => vec![
            OpenCmd {
                program: "zenity",
                args: vec![
                    "--file-selection".into(),
                    "--directory".into(),
                    format!("--title={title}"),
                ],
                raw: false,
            },
            OpenCmd {
                program: "kdialog",
                args: vec![
                    "--getexistingdirectory".into(),
                    dirs::home_dir()
                        .map(|h| h.to_string_lossy().into_owned())
                        .unwrap_or_else(|| ".".into()),
                    "--title".into(),
                    title.into(),
                ],
                raw: false,
            },
        ],
        Os::Windows => vec![OpenCmd {
            program: "powershell",
            args: vec![
                "-NoProfile".into(),
                "-Command".into(),
                format!(
                    "Add-Type -AssemblyName System.Windows.Forms; $d = New-Object System.Windows.Forms.FolderBrowserDialog; $d.Description = '{}'; if ($d.ShowDialog() -eq 'OK') {{ $d.SelectedPath }}",
                    title.replace('\'', "''")
                ),
            ],
            raw: false,
        }],
        Os::Mac => vec![OpenCmd {
            program: "osascript",
            args: vec![
                "-e".into(),
                format!(
                    "POSIX path of (choose folder with prompt \"{}\")",
                    title.replace('"', "'")
                ),
            ],
            raw: false,
        }],
    }
}

/// The system's file pickers for a GPX file (Host a ride → *Import GPX
/// …*, spec 2.7), in order; each prints the chosen file, nothing when
/// cancelled.
pub fn gpx_picker_commands(os: Os, title: &str) -> Vec<OpenCmd> {
    let home = dirs::home_dir()
        .map(|h| h.to_string_lossy().into_owned())
        .unwrap_or_else(|| ".".into());
    match os {
        Os::Linux => vec![
            OpenCmd {
                program: "zenity",
                args: vec![
                    "--file-selection".into(),
                    format!("--title={title}"),
                    "--file-filter=GPX files | *.gpx *.GPX".into(),
                    "--file-filter=All files | *".into(),
                ],
                raw: false,
            },
            OpenCmd {
                program: "kdialog",
                args: vec![
                    "--getopenfilename".into(),
                    home,
                    "GPX files (*.gpx *.GPX)".into(),
                    "--title".into(),
                    title.into(),
                ],
                raw: false,
            },
        ],
        Os::Windows => vec![OpenCmd {
            program: "powershell",
            args: vec![
                "-NoProfile".into(),
                "-Command".into(),
                format!(
                    "Add-Type -AssemblyName System.Windows.Forms; $d = New-Object System.Windows.Forms.OpenFileDialog; $d.Title = '{}'; $d.Filter = 'GPX files (*.gpx)|*.gpx|All files (*.*)|*.*'; if ($d.ShowDialog() -eq 'OK') {{ $d.FileName }}",
                    title.replace('\'', "''")
                ),
            ],
            raw: false,
        }],
        Os::Mac => vec![OpenCmd {
            program: "osascript",
            args: vec![
                "-e".into(),
                format!(
                    "POSIX path of (choose file with prompt \"{}\")",
                    title.replace('"', "'")
                ),
            ],
            raw: false,
        }],
    }
}

/// Runs the first picker of `cmds` that starts on a thread and hands its
/// answer (the path printed, `None`: cancelled) to `done`; `Err` when none
/// starts (the caller opens the console instead).
pub fn run_picker(
    cmds: Vec<OpenCmd>,
    done: impl FnOnce(Result<Option<String>, String>) + Send + 'static,
) -> Result<(), String> {
    // Is any picker there? (a quick start of each, in order)
    let first = cmds
        .iter()
        .position(|c| {
            std::process::Command::new(c.program)
                .arg("--version")
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .stdin(std::process::Stdio::null())
                .status()
                .is_ok()
        })
        .ok_or("no file picker on this system")?;
    let cmd = cmds[first].clone();
    std::thread::Builder::new()
        .name("ocw-file-picker".into())
        .spawn(move || {
            let r = std::process::Command::new(cmd.program)
                .args(&cmd.args)
                .stdin(std::process::Stdio::null())
                .output()
                .map(|o| picked(&String::from_utf8_lossy(&o.stdout)))
                .map_err(|e| format!("{}: {e}", cmd.program));
            done(r);
        })
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// The folder a picker printed (`None`: cancelled).
pub fn picked(output: &str) -> Option<String> {
    let s = output.lines().map(str::trim).find(|l| !l.is_empty())?;
    let s = s.trim_end_matches(['/', '\\']);
    (!s.is_empty()).then(|| s.to_string())
}

/// What a picker found, for the frame to apply: (setting, the result).
#[derive(Resource, Default, Clone)]
pub struct Picked(pub Arc<Mutex<Vec<PickResult>>>);

/// A picker's answer for a setting: the folder (`None`: cancelled).
pub type PickResult = (String, Result<Option<String>, String>);

/// Runs the pickers for `setting` on a thread; `Err` when none starts
/// (the caller opens the console instead).
fn pick_folder(world: &mut World, setting: &str, title: &str) -> Result<(), String> {
    let cmds = picker_commands(Os::current(), title);
    let out = world.get_resource_or_insert_with(Picked::default).0.clone();
    let setting = setting.to_string();
    run_picker(cmds, move |r| {
        out.lock().expect("not poisoned").push((setting, r));
    })
}

/// `… choose`: the folder picker, or the console to type the path.
pub fn choose(world: &mut World, setting: &str, title: &str) -> Result<String, String> {
    let open = world
        .get_resource::<crate::strava::manual::ManualOpen>()
        .is_some_and(|o| o.0);
    if open && pick_folder(world, setting, title).is_ok() {
        return Ok(format!("{title}: choose a folder in the window that opens"));
    }
    if let Some(mut c) = world.get_resource_mut::<ConsoleState>() {
        c.set_open(true);
        c.set_input(format!("set {setting} "));
    }
    Ok(format!(
        "type the folder after \"set {setting} \" (~/ for the home folder) and press Enter"
    ))
}

/// Applies what a picker found (`set KEY "PATH"`, saved in the settings).
fn apply_picked(picked: Option<Res<Picked>>, console: Option<ResMut<ConsoleState>>) {
    let (Some(picked), Some(mut console)) = (picked, console) else {
        return;
    };
    let done: Vec<_> = std::mem::take(&mut *picked.0.lock().expect("not poisoned"));
    for (key, r) in done {
        match r {
            Ok(Some(path)) => console.queue(format!("set {key} \"{}\"", path.replace('"', ""))),
            Ok(None) => info!("{key}: no folder chosen"),
            Err(e) => warn!("{key}: {e}"),
        }
    }
}

pub struct ActivitiesPlugin;

impl Plugin for ActivitiesPlugin {
    fn build(&self, app: &mut App) {
        // A folder set before (tests: a scratch OCW folder) stays.
        if !app.world().contains_resource::<ActivitiesFolder>()
            && let Some(f) = activities_folder()
        {
            app.insert_resource(f);
        }
        session_folder(app.world_mut());
        app.init_resource::<Picked>()
            .add_systems(Update, (apply_picked, session_folder));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root(name: &str) -> ActivitiesFolder {
        let dir =
            std::env::temp_dir().join(format!("ocw-activities-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        ActivitiesFolder {
            dir: dir.join("OCW/Activities"),
            label: "OCW/Activities".into(),
        }
    }

    /// `~/OCW/Activities`; the HUD names it from the home folder on; the
    /// unit tests never get the real home folder.
    #[test]
    fn the_folder_and_its_label() {
        let home = PathBuf::from("/home/ada");
        assert_eq!(
            label(&home.join("OCW/Activities"), Some(&home)),
            "OCW/Activities"
        );
        assert_eq!(label(Path::new("/srv/ocw"), Some(&home)), "/srv/ocw");
        let f = activities_folder().unwrap();
        if std::env::var(ENV_DIR).is_err() {
            assert!(
                f.dir.starts_with(std::env::temp_dir()),
                "{}",
                f.dir.display()
            );
        }
        assert_eq!(f.label, "OCW/Activities");
        assert!(f.dir.ends_with("Activities"));
    }

    /// A recording's folder: `YYYY-MM-DD_HH-MM_<route>` (`freeride`), made
    /// at its start, `_2` for the next one in that minute (case ignored),
    /// its FIT inside named alike, the photos in `media/`; a too-short one
    /// leaves no empty folder.
    #[test]
    fn a_recordings_folder_and_its_files() {
        let root = root("dir");
        let t = 1_794_992_700; // 2026-11-18 09:05 UTC
        let mut a = RecordingDir::create(&root, t, 3600, Some("Puerto – Teide")).unwrap();
        assert_eq!(a.dir, root.dir.join("2026-11-18_10-05_Puerto-Teide"));
        assert_eq!(a.label, "OCW/Activities/2026-11-18_10-05_Puerto-Teide");
        assert!(a.dir.is_dir());
        let b = RecordingDir::create(&root, t + 20, 3600, Some("puerto teide")).unwrap();
        assert_eq!(b.name, "2026-11-18_10-05_puerto-teide_2");
        let fit = a.write_fit(b"FIT").unwrap();
        assert_eq!(fit, a.dir.join("2026-11-18_10-05_Puerto-Teide.fit"));
        assert_eq!(
            a.next_photo(),
            a.dir
                .join("media/2026-11-18_10-05_Puerto-Teide_photo-1.jpg")
        );
        let free = RecordingDir::create(&root, t + 600, 3600, None).unwrap();
        assert_eq!(free.name, "2026-11-18_10-15_freeride");
        b.discard();
        assert!(!b.dir.exists(), "an empty folder goes");
        a.discard();
        assert!(a.dir.exists(), "a folder with files stays");
        let _ = std::fs::remove_dir_all(root.dir.parent().unwrap().parent().unwrap());
    }

    /// Screenshots, loose photos and videos: the session's `media/` – a
    /// new session when the ride changes, kept while it does not.
    #[test]
    fn the_session_folder() {
        let root = root("session");
        let s = SessionFolder::new(&root, 1_795_044_600, 3600, Some("Kandel über Waldkirch"));
        assert_eq!(s.name, "2026-11-19_00-30_Kandel-ueber-Waldkirch");
        let m = s.media(&root);
        assert_eq!(
            m.dir,
            root.dir
                .join("2026-11-19_00-30_Kandel-ueber-Waldkirch/media")
        );
        assert_eq!(
            m.label,
            "OCW/Activities/2026-11-19_00-30_Kandel-ueber-Waldkirch/media"
        );
        // In an app: set from the activities folder, changed with it.
        let mut w = World::new();
        w.insert_resource(root.clone());
        session_folder(&mut w);
        let p = w.resource::<PhotoFolder>().clone();
        assert!(p.dir.starts_with(&root.dir) && p.dir.ends_with("media"));
        assert!(p.label.ends_with("_freeride/media"), "{}", p.label);
        session_folder(&mut w);
        assert_eq!(w.resource::<PhotoFolder>(), &p, "kept");
        let other = ActivitiesFolder {
            dir: root.dir.join("x"),
            label: "~/x".into(),
        };
        w.insert_resource(other.clone());
        session_folder(&mut w);
        assert!(w.resource::<PhotoFolder>().dir.starts_with(&other.dir));
        assert!(!root.dir.exists(), "nothing is made before a file is saved");
    }

    #[test]
    fn the_folder_pickers_per_system() {
        let l = picker_commands(Os::Linux, "OCW folder");
        assert_eq!(l[0].program, "zenity");
        assert!(l[0].args.contains(&"--directory".to_string()));
        assert_eq!(l[1].program, "kdialog");
        let w = picker_commands(Os::Windows, "Ada's folder");
        assert_eq!(w[0].program, "powershell");
        assert!(w[0].args[2].contains("FolderBrowserDialog"));
        assert!(w[0].args[2].contains("Ada''s folder"), "quoted");
        let m = picker_commands(Os::Mac, "x");
        assert!(m[0].args[1].starts_with("POSIX path of (choose folder"));
        assert_eq!(picked("/home/ada/Rides/\n"), Some("/home/ada/Rides".into()));
        assert_eq!(picked("\n  \n"), None);
        assert_eq!(
            picked("C:\\Users\\Ada\\Rides\r\n"),
            Some("C:\\Users\\Ada\\Rides".into())
        );
    }

    /// Host a ride → *Import GPX …* (spec 2.7): a file picker for GPX
    /// files on each system.
    #[test]
    fn the_gpx_file_pickers_per_system() {
        let l = gpx_picker_commands(Os::Linux, "Import GPX");
        assert_eq!(l[0].program, "zenity");
        assert!(l[0].args.contains(&"--file-selection".to_string()));
        assert!(!l[0].args.contains(&"--directory".to_string()));
        assert!(l[0].args.iter().any(|a| a.contains("*.gpx")));
        assert_eq!(l[1].program, "kdialog");
        assert_eq!(l[1].args[0], "--getopenfilename");
        let w = gpx_picker_commands(Os::Windows, "Bea's GPX");
        assert!(w[0].args[2].contains("OpenFileDialog"));
        assert!(w[0].args[2].contains("*.gpx"));
        assert!(w[0].args[2].contains("Bea''s GPX"), "quoted");
        let m = gpx_picker_commands(Os::Mac, "x");
        assert!(m[0].args[1].starts_with("POSIX path of (choose file"));
    }
}
