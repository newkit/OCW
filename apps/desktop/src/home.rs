//! The OCW folder in the desktop app (spec 3.2.4a): where it is
//! ([`ocw_worldstore::home::UserDirs`], the same for OCW Studio and the
//! server), the *OCW folder* setting `files.home` with its move, and the
//! first start's move from the old places.
//!
//! - **`files.home [FOLDER|default|choose]`** (the setting's command; Settings
//!   → Account → Folders: *OCW folder: change* opens a folder picker):
//!   another folder asks **"Move your existing data (config, activities,
//!   routes, …) to the new folder?"** – `files.move yes` copies every file,
//!   checks each copy byte for byte, deletes the old ones, writes the
//!   pointer file and starts the app again there; `files.move no` (*Keep it
//!   where it is*) only points the app to the new folder (it starts empty);
//!   `files.move cancel` changes nothing. A move that fails part way keeps
//!   every old file (the copies made stay too), the app stays where it was
//!   and the page says what is where.
//! - **The first start** after v9.04 with data in the old places
//!   (`~/.config/ocw/`, the user files of `~/.local/share/ocw/`,
//!   `~/Activities/OCW/`): the menu opens on **"Move your data into
//!   ~/OCW?"** – *Move* (`files.migrate yes`), *Not now* (asked again at
//!   the next start), *Never* (`[files] migrate = "never"` in `ocw.toml`;
//!   the old places stay in use). The S recordings' folders `YYYY-MM-DD
//!   <place>` get the new names (`YYYY-MM-DD_HH-MM_<place>`, the FIT file
//!   named alike, the photos in `media/`), the day folders of screenshots
//!   `YYYY-MM-DD_00-00_photos/media/`; the ride records' sidecars are
//!   rewritten to the files' new paths. Not asked in scripted, captured or
//!   kiosk runs and when a test folder is set (`OCW_HOME`, `OCW_CONFIG_DIR`,
//!   `OCW_DATA_DIR`, `OCW_ACTIVITIES_DIR`); `files.migrate ask` opens it.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use bevy::prelude::*;
use clap::{Arg, Command};
use ocw_client::files;
use ocw_client::menu::model::Action;
use ocw_client::menu::pages::Page as SubPage;
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, ConsoleState, Permission};
use ocw_ui::menu::MenuState;
use ocw_worldstore::home::{self as h, Source, Step, System, UserDirs};

/// What the app knows of the OCW folder.
#[derive(Resource, Debug, Clone)]
pub struct Home {
    pub dirs: UserDirs,
    pub sys: System,
    /// The question open on the page, if any.
    pub question: Option<Question>,
    /// What the last move did (the page's text).
    pub status: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Question {
    /// The first start's "Move your data into ~/OCW?".
    Migrate,
    /// "Move your existing data to the new folder?".
    Move { to: PathBuf },
}

impl Home {
    /// This machine's.
    pub fn current() -> Option<Self> {
        Some(Self {
            dirs: UserDirs::resolve()?,
            sys: System::current(),
            question: None,
            status: None,
        })
    }

    /// All below `home` (tests: never the real home folder).
    #[cfg(test)]
    pub fn under(home: &Path) -> Self {
        let sys = System::under(home);
        Self {
            dirs: UserDirs::resolve_with(&sys, &|_| None).expect("a home folder"),
            sys,
            question: None,
            status: None,
        }
    }

    /// The folder as the rider sees it (`~/OCW`).
    pub fn shown(&self, p: &Path) -> String {
        h::display(p, self.sys.home.as_deref())
    }

    /// The setting's value for the folder now (`default` or the path).
    fn setting_value(&self) -> String {
        if self.sys.default_root().as_deref() == Some(self.dirs.root.as_path()) {
            "default".into()
        } else {
            self.dirs.root.display().to_string()
        }
    }
}

/// A move: its files, the old folders to tidy up, the sidecars to fix.
#[derive(Debug, Clone, Default)]
pub struct Plan {
    pub steps: Vec<Step>,
    pub prune: Vec<PathBuf>,
    /// Old → new paths (files or folders) for the ride records' sidecars.
    pub rewrites: Vec<(PathBuf, PathBuf)>,
    /// The new place's ride records.
    pub rides: PathBuf,
    /// The OCW folder after the move (the pointer file names it).
    pub root: PathBuf,
}

/// The first start's move: the old config and data folders' user files
/// ([`h::old_place_steps`]) and the old activities folder, its S
/// recordings' and day folders renamed (spec 3.2.4a).
pub fn migration_plan(sys: &System, from: &UserDirs, to: &Path) -> Plan {
    let dest = UserDirs::at(to, Source::Default);
    let mut plan = Plan {
        steps: h::old_place_steps(sys, &dest),
        prune: h::old_place_folders(sys),
        rides: dest.rides(),
        root: to.to_path_buf(),
        ..Plan::default()
    };
    // The test overrides point elsewhere: not part of the old places.
    if from.activities != dest.activities {
        let (steps, rewrites) = activity_steps(&from.activities, &dest.activities);
        plan.steps.extend(steps);
        plan.rewrites.extend(rewrites);
        plan.prune.push(from.activities.clone());
        // `~/Activities` itself when the default old folder leaves it empty.
        if let Some(parent) = from.activities.parent()
            && sys.home.as_ref().map(|h| h.join("Activities")).as_deref() == Some(parent)
        {
            plan.prune.push(parent.to_path_buf());
        }
    }
    // The sidecars name the old ride records' places too.
    if let Some(d) = &sys.data {
        plan.rewrites.push((d.join("rides"), dest.rides()));
    }
    plan
}

/// A free target in `dir` for `name` (`-2`, `-3`, … before the
/// extension), case ignored, against the names planned already.
fn free_target(dir: &Path, name: &str, planned: &mut HashSet<String>) -> PathBuf {
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (name.to_string(), String::new()),
    };
    let mut n = 1;
    loop {
        let candidate = if n == 1 {
            name.to_string()
        } else {
            format!("{stem}-{n}{ext}")
        };
        let p = dir.join(&candidate);
        if planned.insert(p.to_string_lossy().to_lowercase()) {
            return p;
        }
        n += 1;
    }
}

/// The old activities folder's entries moved into `to`: an S recording's
/// folder `YYYY-MM-DD <place>[ N]` and a day's folder `YYYY-MM-DD` under
/// their new names (its FIT named alike, photos and other files in
/// `media/`), other folders and files as they are. Returns the steps and
/// each renamed file's old → new path.
pub fn activity_steps(from: &Path, to: &Path) -> (Vec<Step>, Vec<(PathBuf, PathBuf)>) {
    let mut steps = Vec::new();
    let mut rewrites = Vec::new();
    let mut taken: Vec<String> = std::fs::read_dir(to)
        .map(|r| {
            r.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    let mut planned = HashSet::new();
    let Ok(rd) = std::fs::read_dir(from) else {
        return (steps, rewrites);
    };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let name = e.file_name().to_string_lossy().into_owned();
        let path = e.path();
        if !path.is_dir() {
            steps.push((path, to.join(&name)));
            continue;
        }
        let tops: Vec<String> = std::fs::read_dir(&path)
            .map(|r| {
                r.flatten()
                    .filter(|e| e.path().is_file())
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        let refs: Vec<&str> = tops.iter().map(String::as_str).collect();
        let Some(base) = files::old_folder_name(&name, &refs) else {
            steps.extend(h::tree_steps(&path, &to.join(&name)));
            continue;
        };
        let new = files::unique(&base, &taken);
        taken.push(new.clone());
        let dir = to.join(&new);
        let media = dir.join(files::MEDIA);
        let mut fit_done = false;
        for (old, _) in h::tree_steps(&path, &dir) {
            let rel = old.strip_prefix(&path).unwrap_or(&old).to_path_buf();
            let file = rel
                .file_name()
                .map(|f| f.to_string_lossy().into_owned())
                .unwrap_or_default();
            let top = rel.components().count() == 1;
            let target = match files::old_recording_file(&file) {
                Some((_, None)) if top && !fit_done => {
                    fit_done = true;
                    free_target(&dir, &files::fit_name(&new), &mut planned)
                }
                Some((_, Some(n))) if top => {
                    free_target(&media, &files::photo_name(&new, n), &mut planned)
                }
                _ => {
                    let sub = rel.parent().map(Path::to_path_buf).unwrap_or_default();
                    free_target(
                        &media.join(sub),
                        &files::sanitize_file_name(&file),
                        &mut planned,
                    )
                }
            };
            rewrites.push((old.clone(), target.clone()));
            steps.push((old, target));
        }
    }
    (steps, rewrites)
}

/// The *OCW folder* setting's move: the folders of `from` to `to` (from
/// the old places: [`migration_plan`] into `to`).
pub fn plan_to(sys: &System, from: &UserDirs, to: &Path) -> Plan {
    if from.source == Source::Legacy {
        return migration_plan(sys, from, to);
    }
    let dest = UserDirs::at(to, Source::Pointer);
    Plan {
        steps: h::relocation_steps(from, to),
        prune: vec![
            from.config.clone(),
            from.activities.clone(),
            from.routes.clone(),
            from.workouts.clone(),
            from.profiles.clone(),
            from.studio.clone(),
            from.root.clone(),
        ],
        rewrites: vec![
            (from.activities.clone(), dest.activities.clone()),
            (from.rides(), dest.rides()),
        ],
        rides: dest.rides(),
        root: to.to_path_buf(),
    }
}

/// The ride records' sidecars (`*.toml` below `rides`) with the paths of
/// moved files and folders replaced: every string value that is one of
/// the old paths or lies below one (compared as paths, so `/` and `\`
/// both count on Windows) gets the first matching pair's new path. The
/// files are read and written as TOML (Windows paths are literal strings
/// there). Returns the files changed.
pub fn rewrite_sidecars(rides: &Path, pairs: &[(PathBuf, PathBuf)]) -> usize {
    fn moved(s: &str, pairs: &[(PathBuf, PathBuf)]) -> Option<String> {
        let p = Path::new(s);
        pairs.iter().find_map(|(old, new)| {
            let rest = p.strip_prefix(old).ok()?;
            let to = if rest.as_os_str().is_empty() {
                new.clone()
            } else {
                new.join(rest)
            };
            Some(to.to_string_lossy().into_owned())
        })
    }
    fn walk(v: &mut toml::Value, pairs: &[(PathBuf, PathBuf)]) -> bool {
        match v {
            toml::Value::String(s) => match moved(s, pairs) {
                Some(n) if n != *s => {
                    *s = n;
                    true
                }
                _ => false,
            },
            toml::Value::Array(a) => a.iter_mut().fold(false, |c, v| walk(v, pairs) | c),
            toml::Value::Table(t) => t.iter_mut().fold(false, |c, (_, v)| walk(v, pairs) | c),
            _ => false,
        }
    }
    let mut changed = 0;
    for (file, _) in h::tree_steps(rides, rides) {
        if file.extension().is_none_or(|e| e != "toml") {
            continue;
        }
        let Some(mut value) = std::fs::read_to_string(&file)
            .ok()
            .and_then(|t| t.parse::<toml::Table>().ok())
            .map(toml::Value::Table)
        else {
            continue;
        };
        if walk(&mut value, pairs)
            && let Ok(text) = toml::to_string_pretty(&value)
            && std::fs::write(&file, text).is_ok()
        {
            changed += 1;
        }
    }
    changed
}

/// Runs a move (on its thread): copy, check, delete, fix the sidecars,
/// point the app to the new folder. The text says what happened.
pub fn run(plan: &Plan, sys: &System) -> Result<String, String> {
    let report = h::move_files(&plan.steps, &plan.prune).map_err(|e| {
        format!(
            "Moving stopped: {e}. OCW stays in its folder; the files copied so far are in {} too.",
            plan.root.display()
        )
    })?;
    rewrite_sidecars(&plan.rides, &plan.rewrites);
    h::write_pointer(sys, &plan.root).map_err(|e| {
        format!(
            "Moved, but the pointer to {} could not be written ({e})",
            plan.root.display()
        )
    })?;
    let mb = report.bytes as f64 / 1e6;
    let mut s = format!(
        "Moved {} files ({mb:.1} MB) to {}.",
        report.files,
        plan.root.display()
    );
    if !report.left.is_empty() {
        s.push_str(&format!(
            " {} old files could not be deleted and are still in their old places (e.g. {}).",
            report.left.len(),
            report.left[0].display()
        ));
    }
    Ok(s)
}

/// A move running on its thread.
#[derive(Resource, Default, Clone)]
pub struct Job(pub Arc<Mutex<Option<Result<String, String>>>>);

/// Restarts the app this many frames from now (the console lines queued
/// before it run first).
#[derive(Resource)]
pub struct RestartPending(pub u32);

fn start_job(world: &mut World, plan: Plan) {
    let sys = world.resource::<Home>().sys.clone();
    let job = Job::default();
    let out = job.0.clone();
    world.insert_resource(job);
    let spawned = std::thread::Builder::new()
        .name("ocw-move-data".into())
        .spawn(move || {
            let r = run(&plan, &sys);
            *out.lock().expect("not poisoned") = Some(r);
        });
    if let Err(e) = spawned {
        let job = world.resource::<Job>().0.clone();
        *job.lock().expect("not poisoned") = Some(Err(e.to_string()));
    }
}

/// Picks up a finished move: restart there, or say what went wrong.
fn poll_job(world: &mut World) {
    let Some(job) = world.get_resource::<Job>().cloned() else {
        return;
    };
    let Some(result) = job.0.lock().expect("not poisoned").take() else {
        return;
    };
    world.remove_resource::<Job>();
    let mut home = world.resource_mut::<Home>();
    home.question = None;
    match result {
        Ok(s) => {
            info!("files: {s}");
            home.status = Some(format!("{s} Starting again there."));
            world.insert_resource(RestartPending(3));
        }
        Err(e) => {
            warn!("files: {e}");
            home.status = Some(e);
            let v = home.setting_value();
            set_back(world, &v);
        }
    }
}

/// Writes the setting back to the folder in use (a cancelled or failed
/// change; `set` applies it, which changes nothing then).
fn set_back(world: &mut World, value: &str) {
    if let Some(mut c) = world.get_resource_mut::<ConsoleState>() {
        c.queue(format!("set files.home \"{value}\""));
    }
}

fn restart_when_pending(world: &mut World) {
    let Some(mut p) = world.get_resource_mut::<RestartPending>() else {
        return;
    };
    if p.0 > 0 {
        p.0 -= 1;
        return;
    }
    world.remove_resource::<RestartPending>();
    // Tests keep the process.
    if !cfg!(test) {
        crate::restart::restart_app(world);
    }
}

fn open_page(world: &mut World, page: SubPage) {
    if let Some(mut m) = world.get_resource_mut::<MenuState>() {
        m.queue(Action::OpenSub(page));
    }
}

/// `files.home FOLDER`: the folder for the setting's value.
fn target_of(home: &Home, value: &str) -> Option<PathBuf> {
    match value.trim().trim_matches('"') {
        "" | "default" => home.sys.default_root(),
        v => h::expand(v, home.sys.home.as_deref()),
    }
}

fn files_home(world: &mut World, value: Option<&str>) -> Result<String, String> {
    let home = world.get_resource::<Home>().ok_or("no OCW folder")?.clone();
    let Some(value) = value else {
        let mut s = format!(
            "OCW folder: {} ({})",
            home.shown(&home.dirs.root),
            match home.dirs.source {
                Source::Env => "OCW_HOME",
                Source::Pointer => "chosen",
                Source::Default => "default",
                Source::Legacy => "not moved yet: the old places are in use",
            }
        );
        s.push_str(&format!(
            "; activities in {}, config in {}",
            home.shown(&home.dirs.activities),
            home.shown(&home.dirs.config)
        ));
        return Ok(s);
    };
    if value == "choose" {
        return crate::activities::choose(world, "files.home", "OCW folder");
    }
    let to = target_of(&home, value).ok_or("no home folder")?;
    if to == home.dirs.root && home.dirs.source != Source::Legacy {
        return Ok(format!("OCW folder: {} (unchanged)", home.shown(&to)));
    }
    if home.dirs.source == Source::Env {
        return Err("OCW_HOME names the OCW folder for this run".into());
    }
    if !to.is_absolute() {
        return Err(format!("{}: give a whole path (or ~/…)", to.display()));
    }
    let shown = home.shown(&to);
    let mut home = world.resource_mut::<Home>();
    home.question = Some(Question::Move { to });
    home.status = None;
    open_page(world, SubPage::FilesMove);
    Ok(format!(
        "{} ({shown}: files.move yes / no / cancel)",
        ocw_client::menu::files::MOVE_QUESTION
    ))
}

fn files_move(world: &mut World, answer: &str) -> Result<String, String> {
    let home = world.get_resource::<Home>().ok_or("no OCW folder")?.clone();
    let Some(Question::Move { to }) = home.question.clone() else {
        return Err("no folder change to answer (files.home FOLDER first)".into());
    };
    match answer {
        "yes" => {
            if world.contains_resource::<Job>() {
                return Err("a move is running".into());
            }
            let plan = plan_to(&home.sys, &home.dirs, &to);
            let n = plan.steps.len();
            world.resource_mut::<Home>().status =
                Some(format!("Moving {n} files to {}…", home.shown(&to)));
            start_job(world, plan);
            Ok(format!("moving {n} files to {}", to.display()))
        }
        "no" => {
            h::write_pointer(&home.sys, &to).map_err(|e| e.to_string())?;
            let v = home.setting_value();
            let mut home = world.resource_mut::<Home>();
            home.question = None;
            home.status = Some(format!(
                "OCW uses {} from now on (your data stays in {}). Starting again there.",
                to.display(),
                home.dirs.root.display()
            ));
            set_back(world, &v);
            world.insert_resource(RestartPending(3));
            Ok(format!("OCW folder: {} (data not moved)", to.display()))
        }
        _ => {
            let v = home.setting_value();
            world.resource_mut::<Home>().question = None;
            set_back(world, &v);
            Ok(format!(
                "OCW folder: {} (unchanged)",
                home.shown(&home.dirs.root)
            ))
        }
    }
}

fn files_migrate(world: &mut World, answer: &str) -> Result<String, String> {
    let home = world.get_resource::<Home>().ok_or("no OCW folder")?.clone();
    if home.dirs.source != Source::Legacy {
        return Ok(format!(
            "nothing to move: your data is in {}",
            home.shown(&home.dirs.root)
        ));
    }
    match answer {
        "ask" => {
            world.resource_mut::<Home>().question = Some(Question::Migrate);
            open_page(world, SubPage::FilesMigrate);
            Ok(ocw_client::menu::files::MIGRATE_QUESTION.to_string())
        }
        "yes" => {
            if world.contains_resource::<Job>() {
                return Err("a move is running".into());
            }
            let plan = migration_plan(&home.sys, &home.dirs, &home.dirs.root);
            let n = plan.steps.len();
            world.resource_mut::<Home>().status = Some(format!(
                "Moving {n} files to {}…",
                home.shown(&home.dirs.root)
            ));
            start_job(world, plan);
            Ok(format!("moving {n} files to {}", home.dirs.root.display()))
        }
        "never" => {
            world.resource_mut::<Home>().question = None;
            let files = world
                .get_resource::<crate::config::ConfigFiles>()
                .cloned()
                .ok_or("no config file")?;
            crate::config::save_files_migrate(&files, "never")?;
            Ok(
                "your data stays in the old places (Settings -> Account -> Folders moves it later)"
                    .into(),
            )
        }
        _ => {
            world.resource_mut::<Home>().question = None;
            Ok("asked again at the next start".into())
        }
    }
}

/// Whether the first start's question may open by itself: not in
/// scripted, captured or kiosk runs, not with a test folder set.
pub fn may_ask(args: Option<&crate::Args>, env: &dyn Fn(&str) -> bool) -> bool {
    let test_folder = [h::ENV_HOME, h::ENV_CONFIG, h::ENV_DATA, h::ENV_ACTIVITIES]
        .iter()
        .any(|k| env(k));
    let scripted = args.is_none_or(|a| {
        a.screenshot.is_some()
            || a.capture.is_some()
            || a.portrait.is_some()
            || a.no_hearts
            || !a.commands.is_empty()
            || !a.exec.is_empty()
            || !a.timed.is_empty()
            || a.settings_file.is_some()
    });
    !test_folder && !scripted
}

fn ask_at_start(world: &mut World) {
    let Some(home) = world.get_resource::<Home>() else {
        return;
    };
    if !home.dirs.move_pending(&home.sys) {
        return;
    }
    let env = |k: &str| std::env::var_os(k).is_some_and(|v| !v.is_empty());
    if !may_ask(world.get_resource::<crate::Args>(), &env) {
        return;
    }
    info!("files: data in the old places; asking to move it into the OCW folder");
    world.resource_mut::<Home>().question = Some(Question::Migrate);
    open_page(world, SubPage::FilesMigrate);
}

/// The rows of the Folders page and of the questions (the desktop's menu
/// hooks).
pub fn rows(world: &World, page: SubPage) -> Option<Vec<ocw_client::menu::pages::Row>> {
    let home = world.get_resource::<Home>()?;
    match page {
        SubPage::Folders => {
            let default = home.dirs.source == Source::Default;
            Some(ocw_client::menu::files::folder_rows(
                &home.shown(&home.dirs.root),
                default,
            ))
        }
        SubPage::FilesMove => {
            let to = match &home.question {
                Some(Question::Move { to }) => home.shown(to),
                _ => return Some(Vec::new()),
            };
            Some(ocw_client::menu::files::move_rows(&to))
        }
        SubPage::FilesMigrate => Some(ocw_client::menu::files::migrate_rows(
            &home.shown(&home.dirs.root),
        )),
        _ => None,
    }
}

/// The pages' text beyond their question: the folders and the last
/// move's result.
pub fn text(world: &World, page: SubPage) -> Vec<String> {
    let Some(home) = world.get_resource::<Home>() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    match (page, &home.question) {
        (SubPage::FilesMove, Some(Question::Move { to })) => out.push(format!(
            "From {} to {}.",
            home.shown(&home.dirs.root),
            home.shown(to)
        )),
        (SubPage::FilesMigrate, _) => {
            let old: Vec<String> = [
                home.sys.config.clone(),
                home.sys.data.clone(),
                Some(home.dirs.activities.clone()),
            ]
            .into_iter()
            .flatten()
            .map(|p| home.shown(&p))
            .collect();
            out.push(format!(
                "Now in {}; the world cache and logs stay where they are.",
                old.join(", ")
            ));
        }
        (SubPage::Folders, _) if home.dirs.source == Source::Legacy => out.push(format!(
            "Your data is still in the old places; choosing a folder moves it there (or files.migrate ask for {}).",
            home.shown(&home.dirs.root)
        )),
        _ => {}
    }
    if matches!(
        page,
        SubPage::FilesMove | SubPage::FilesMigrate | SubPage::Folders
    ) && let Some(s) = &home.status
    {
        out.push(s.clone());
    }
    out
}

pub struct HomePlugin {
    /// Overrides [`Home::current`] (tests).
    pub home: Option<Home>,
}

impl Plugin for HomePlugin {
    fn build(&self, app: &mut App) {
        if let Some(home) = self.home.clone().or_else(Home::current) {
            app.insert_resource(home);
        }
        app.add_systems(Startup, ask_at_start)
            .add_systems(Update, (poll_job, restart_when_pending));
        app.console_command(ConsoleCommand::new(
            Permission::User,
            Command::new("files.home")
                .about("The OCW folder, where everything OCW saves for you is (spec 3.2.4a): nothing shows it; a path (~/ for the home folder) or default (~/OCW) asks whether to move your data there (files.move); choose opens a folder picker (setting files.home)")
                .arg(Arg::new("folder")),
            |world, m| files_home(world, m.get_one::<String>("folder").map(String::as_str)),
        ))
        .console_command(ConsoleCommand::new(
            Permission::User,
            Command::new("files.move")
                .about("Answer \"Move your existing data to the new folder?\": yes (copy, check, delete the old files, start again there), no (keep it where it is; the new folder starts empty), cancel")
                .arg(
                    Arg::new("answer")
                        .required(true)
                        .value_parser(["yes", "no", "cancel"]),
                ),
            |world, m| files_move(world, m.get_one::<String>("answer").expect("required")),
        ))
        .console_command(ConsoleCommand::new(
            Permission::User,
            Command::new("files.migrate")
                .about("Move your data from the old places (~/.config/ocw, ~/.local/share/ocw, ~/Activities/OCW) into the OCW folder: yes, no (ask at the next start), never (keep the old places), ask (show the question)")
                .arg(
                    Arg::new("answer")
                        .required(true)
                        .value_parser(["yes", "no", "never", "ask"]),
                ),
            |world, m| files_migrate(world, m.get_one::<String>("answer").expect("required")),
        ));
    }
}

#[cfg(test)]
pub(crate) mod tests;
