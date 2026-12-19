//! Ride → Host a ride → route → *Import GPX …* on the desktop (spec 2.7
//! *GPX routes for hosted rides*, stage 2).
//!
//! - `host.gpx pick` opens the system's file dialog (zenity / kdialog,
//!   PowerShell, osascript – [`crate::activities::gpx_picker_commands`]) on
//!   a thread; without one (and in test runs) the console opens with
//!   `host.gpx import ` to type the path.
//! - `host.gpx import FILE` matches the GPX onto the streamed grid world
//!   (the one ridden, else those kept on this device and
//!   `--streamed-world`; `--grid` names one) **on a thread of its own**:
//!   only the graph blocks the track crosses are fetched, the page shows
//!   "fetching N of M map blocks" meanwhile and the ride goes on.
//! - The result is the preview (`ocw_client::gpx_host`, the page
//!   [`Page::HostGpx`]): the route on a small map, the off-road parts in
//!   amber, the report; `host.gpx name NAME` (`rename` opens the console
//!   with it), `host.gpx trim on|off` (imports again), `host.gpx gap
//!   ride-on|end|part N` (a GPX that leaves the built world and comes
//!   back: the host's answer, spec 4.7.5 Q5 (c); imports again),
//!   `host.gpx cancel`.
//! - `host.gpx host` saves the route into the user's routes
//!   (`NAME.ocw-graph-route` with `NAME.source.gpx`, G6 – listed under Navi
//!   → Routes and rematched on a new version) and chooses it in the host
//!   wizard's plan; the wizard goes on with the time. The hosted server
//!   sends its full text, off-road steps included, in every Welcome (G1
//!   (b), `ServerConfig::shared_route_text`).
//!
//! [`Page::HostGpx`]: ocw_client::menu::pages::Page::HostGpx

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};

use bevy::prelude::*;
use clap::{Arg, ArgAction, Command, value_parser};
use ocw_client::gpx_host::{GpxHostState, GpxPreview};
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, ConsoleState, Permission};
use ocw_ui::gpx_host::GpxHostMenu;
use ocw_world::gpx_import::{GapChoice, ImportOptions};
use ocw_worldstore::stream::grid::gpx::GridGpxImport;

use super::host::HostPlanState;

/// What an import's thread sends back: the import and the grid spec it was
/// matched on, or why not.
type ImportResult = Result<(GridGpxImport, String), String>;

/// A GPX import running on its thread.
#[derive(Resource)]
pub struct GpxJob {
    pub file: PathBuf,
    /// The map blocks fetched and wanted so far.
    progress: Arc<Mutex<(usize, usize)>>,
    done: Mutex<Receiver<ImportResult>>,
    /// What it imports with (kept for the preview and a new import).
    request: Request,
}

/// What an import was asked for.
#[derive(Clone)]
struct Request {
    file: PathBuf,
    gpx_text: String,
    opts: ImportOptions,
    specs: Vec<String>,
    /// Where `host.gpx host` saves the route (`--into`; default: the
    /// user's routes).
    into: Option<PathBuf>,
}

/// The last import's result, for the preview and `host.gpx host`.
#[derive(Resource)]
pub struct GpxReady {
    pub import: GridGpxImport,
    /// The grid spec it was matched on.
    pub spec: String,
    request: Request,
}

/// Holds an import's thread before it starts while set (tests: the frames
/// that come while an import runs).
#[derive(Resource, Clone, Default)]
pub struct GpxImportHold(pub Arc<std::sync::atomic::AtomicBool>);

/// What the file dialog chose (the frame applies it).
#[derive(Resource, Default, Clone)]
struct GpxPicked(Arc<Mutex<Option<PickAnswer>>>);

/// The file dialog's answer: the path (`None`: cancelled), or why it failed.
type PickAnswer = Result<Option<String>, String>;

pub fn build(app: &mut App) {
    build_save(app);
    app.init_resource::<GpxHostMenu>()
        .init_resource::<GpxPicked>()
        .add_systems(Update, (apply_picked, poll_job));
    app.console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("host.gpx")
            .about("Host a ride from a GPX file (Ride -> Host a ride -> route -> Import GPX): pick, import FILE, name NAME, rename, trim on|off, gap ride-on|end|part N, host, cancel, status")
            .subcommand(Command::new("pick").about("Choose the GPX file in the system's file dialog"))
            .subcommand(
                Command::new("import")
                    .about("Match a GPX file onto the streamed grid world in the background (only the map blocks it crosses); the preview follows")
                    .arg(Arg::new("file").required(true).value_parser(value_parser!(PathBuf)))
                    .arg(Arg::new("grid").long("grid").help("The grid world (default: the one ridden, else the grids kept here)"))
                    .arg(Arg::new("name").long("name").help("The route's name (default: the GPX track's)"))
                    .arg(
                        Arg::new("no-trim")
                            .long("no-trim")
                            .action(ArgAction::SetTrue)
                            .help("Keep the ends near home"),
                    )
                    .arg(
                        Arg::new("gap")
                            .long("gap")
                            .help("After a gap in the built world: ride-on (default), end, or part N (spec 4.7.5 Q5)"),
                    )
                    .arg(
                        Arg::new("into")
                            .long("into")
                            .value_parser(value_parser!(PathBuf))
                            .help("Save the hosted route into this folder (default: your routes folder)"),
                    ),
            )
            .subcommand(
                Command::new("name")
                    .about("Give the imported route another name")
                    .arg(Arg::new("name").num_args(1..).required(true)),
            )
            .subcommand(Command::new("rename").about("Type the route's name in the console"))
            .subcommand(
                Command::new("trim")
                    .about("Trim the ends near home (on) or keep them (off): imports again")
                    .arg(Arg::new("on").required(true).value_parser(["on", "off"])),
            )
            .subcommand(
                Command::new("gap")
                    .about("A GPX that leaves the built world and comes back: ride on over the built roads (ride-on), end the route at the gap (end) or ride one part only (part N); imports again")
                    .arg(Arg::new("how").num_args(1..=2).required(true)),
            )
            .subcommand(Command::new("host").about("Save the imported route and choose it for the hosted ride"))
            .subcommand(Command::new("cancel").about("Stop the import, forget the preview"))
            .subcommand(Command::new("status").about("The import's state")),
        |world, m| match m.subcommand() {
            Some(("pick", _)) => pick(world),
            Some(("import", s)) => {
                let file = s.get_one::<PathBuf>("file").expect("required").clone();
                let rule = super::import_rule(world);
                let gap = match s.get_one::<String>("gap") {
                    Some(g) => GapChoice::parse(g)
                        .ok_or_else(|| format!("--gap {g:?}: ride-on, end or part N"))?,
                    None => GapChoice::RideOn,
                };
                let opts = ImportOptions {
                    name: s.get_one::<String>("name").cloned(),
                    rule,
                    trim_near_home: !s.get_flag("no-trim"),
                    gap,
                };
                start_import(
                    world,
                    &file,
                    opts,
                    s.get_one::<String>("grid").cloned(),
                    s.get_one::<PathBuf>("into").cloned(),
                )
            }
            Some(("name", s)) => {
                let name: Vec<String> = s
                    .get_many::<String>("name")
                    .map(|v| v.cloned().collect())
                    .unwrap_or_default();
                rename(world, name.join(" ").trim_matches('"'))
            }
            Some(("rename", _)) => {
                let name = world
                    .get_resource::<GpxReady>()
                    .map(|r| r.import.import.name.clone())
                    .ok_or("nothing imported yet (host.gpx pick)")?;
                let mut c = world.resource_mut::<ConsoleState>();
                c.set_open(true);
                c.set_input(format!("host.gpx name {name}"));
                Ok("type the route's name and press Enter".into())
            }
            Some(("trim", s)) => {
                let on = s.get_one::<String>("on").is_some_and(|v| v == "on");
                trim(world, on)
            }
            Some(("gap", s)) => {
                let how: Vec<String> = s
                    .get_many::<String>("how")
                    .map(|v| v.cloned().collect())
                    .unwrap_or_default();
                gap(world, &how.join(" "))
            }
            Some(("host", _)) => host(world),
            Some(("cancel", _)) => {
                cancel(world);
                Ok("GPX import cancelled".into())
            }
            _ => Ok(status(world)),
        },
    ));
}

fn set_state(world: &mut World, state: GpxHostState) {
    let mut m = world.resource_mut::<GpxHostMenu>();
    if m.0 != state {
        m.0 = state;
    }
}

fn file_label(file: &Path) -> String {
    file.file_name().map_or_else(
        || file.display().to_string(),
        |n| n.to_string_lossy().into(),
    )
}

/// `host.gpx pick`: the file dialog, or the console to type the path.
fn pick(world: &mut World) -> Result<String, String> {
    let open = world
        .get_resource::<crate::strava::manual::ManualOpen>()
        .is_some_and(|o| o.0);
    if open {
        let out = world.resource::<GpxPicked>().0.clone();
        let cmds = crate::activities::gpx_picker_commands(
            crate::strava::manual::Os::current(),
            "Host a ride: choose a GPX file",
        );
        if crate::activities::run_picker(cmds, move |r| {
            *out.lock().expect("not poisoned") = Some(r);
        })
        .is_ok()
        {
            set_state(world, GpxHostState::Picking);
            return Ok("choose the GPX file in the window that opens".into());
        }
    }
    let mut c = world.resource_mut::<ConsoleState>();
    c.set_open(true);
    c.set_input("host.gpx import ".to_owned());
    Ok("type the GPX file's path after \"host.gpx import \" and press Enter".into())
}

/// The file dialog's answer: the import, or back to the start.
fn apply_picked(
    picked: Res<GpxPicked>,
    mut console: ResMut<ConsoleState>,
    mut menu: ResMut<GpxHostMenu>,
) {
    let Some(r) = picked.0.lock().expect("not poisoned").take() else {
        return;
    };
    match r {
        Ok(Some(path)) => console.queue(format!("host.gpx import \"{}\"", path.replace('"', ""))),
        Ok(None) => {
            info!("host.gpx: no file chosen");
            menu.0 = GpxHostState::Idle;
        }
        Err(e) => {
            warn!("host.gpx: {e}");
            menu.0 = GpxHostState::Failed {
                file: String::new(),
                why: e,
            };
        }
    }
}

/// `host.gpx import`: reads the file and starts the import's thread.
fn start_import(
    world: &mut World,
    file: &Path,
    mut opts: ImportOptions,
    grid: Option<String>,
    into: Option<PathBuf>,
) -> Result<String, String> {
    let label = file_label(file);
    let gpx_text = match std::fs::read_to_string(file) {
        Ok(t) => t,
        Err(e) => {
            let why = format!("cannot read {label}: {e}");
            set_state(
                world,
                GpxHostState::Failed {
                    file: label,
                    why: why.clone(),
                },
            );
            return Err(why);
        }
    };
    let Some(specs) = super::grid_import_specs(world, grid) else {
        let why = "Host a ride imports a GPX onto a streamed grid world: ride one first (World -> Change world)".to_owned();
        set_state(
            world,
            GpxHostState::Failed {
                file: label,
                why: why.clone(),
            },
        );
        return Err(why);
    };
    if opts.name.is_none() && ocw_world::gpx::Gpx::parse(&gpx_text).is_ok_and(|g| g.name.is_none())
    {
        opts.name = file.file_stem().map(|s| s.to_string_lossy().into_owned());
    }
    let request = Request {
        file: file.to_path_buf(),
        gpx_text,
        opts,
        specs,
        into,
    };
    spawn(world, request)?;
    Ok(format!(
        "importing {label} in the background: only the map blocks it crosses are fetched"
    ))
}

/// Starts the import's thread (a running one is dropped: its result is
/// ignored).
fn spawn(world: &mut World, request: Request) -> Result<(), String> {
    let args = world.resource::<crate::Args>().clone();
    let progress = Arc::new(Mutex::new((0usize, 0usize)));
    let (tx, rx) = channel();
    let (p, r) = (progress.clone(), request.clone());
    let hold = world.get_resource::<GpxImportHold>().map(|h| h.0.clone());
    std::thread::Builder::new()
        .name("ocw-gpx-import".into())
        .spawn(move || {
            while hold
                .as_ref()
                .is_some_and(|h| h.load(std::sync::atomic::Ordering::Relaxed))
            {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            let got = crate::world_stream::import_gpx_on_grids(
                &args,
                &r.specs,
                &r.gpx_text,
                &r.opts,
                &mut |b| {
                    *p.lock().expect("not poisoned") = (b.done, b.wanted.len());
                },
            );
            let _ = tx.send(got);
        })
        .map_err(|e| format!("cannot start the import: {e}"))?;
    set_state(
        world,
        GpxHostState::Importing {
            file: file_label(&request.file),
            done: 0,
            wanted: 0,
        },
    );
    world.insert_resource(GpxJob {
        file: request.file.clone(),
        progress,
        done: Mutex::new(rx),
        request,
    });
    Ok(())
}

/// The import's progress on the page; its result as the preview.
fn poll_job(world: &mut World) {
    let Some(job) = world.get_resource::<GpxJob>() else {
        return;
    };
    let (done, wanted) = *job.progress.lock().expect("not poisoned");
    let result = job.done.lock().expect("not poisoned").try_recv();
    let file = file_label(&job.file);
    match result {
        Err(std::sync::mpsc::TryRecvError::Empty) => {
            set_state(world, GpxHostState::Importing { file, done, wanted });
        }
        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
            world.remove_resource::<GpxJob>();
            set_state(
                world,
                GpxHostState::Failed {
                    file,
                    why: "the import stopped".into(),
                },
            );
        }
        Ok(r) => {
            let job = world.remove_resource::<GpxJob>().expect("checked");
            match r {
                Ok((import, spec)) => {
                    info!("host.gpx: {}", import.summary());
                    let preview = preview_of(&import, &job.request);
                    world.insert_resource(GpxReady {
                        import,
                        spec,
                        request: job.request,
                    });
                    set_state(world, GpxHostState::Ready(Box::new(preview)));
                }
                Err(why) => {
                    warn!("host.gpx: {file}: {why}");
                    world.remove_resource::<GpxReady>();
                    set_state(world, GpxHostState::Failed { file, why });
                }
            }
        }
    }
}

fn preview_of(got: &GridGpxImport, request: &Request) -> GpxPreview {
    GpxPreview::of_grid(got, &file_label(&request.file), request.opts.trim_near_home)
}

/// `host.gpx name NAME`.
fn rename(world: &mut World, name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("a route needs a name".into());
    }
    let mut ready = world
        .get_resource_mut::<GpxReady>()
        .ok_or("nothing imported yet (host.gpx pick)")?;
    ready.import.import.rename(name);
    ready.request.opts.name = Some(name.to_owned());
    let preview = preview_of(&ready.import, &ready.request);
    set_state(world, GpxHostState::Ready(Box::new(preview)));
    Ok(format!("the route's name: {name}"))
}

/// `host.gpx trim on|off`: the same GPX imported again.
fn trim(world: &mut World, on: bool) -> Result<String, String> {
    let ready = world
        .remove_resource::<GpxReady>()
        .ok_or("nothing imported yet (host.gpx pick)")?;
    let mut request = ready.request;
    request.opts.trim_near_home = on;
    // The same grid it was matched on.
    request.specs = vec![ready.spec];
    // The edited name stays.
    request.opts.name = Some(ready.import.import.name.clone());
    spawn(world, request)?;
    Ok(format!(
        "importing again {} trimming near home",
        if on { "with" } else { "without" }
    ))
}

/// `host.gpx gap ride-on|end|part N|next|prev`: the host's answer for a
/// GPX that leaves the built world and comes back (spec 4.7.5 Q5 (c)); the
/// same GPX imported again with it.
fn gap(world: &mut World, how: &str) -> Result<String, String> {
    let ready = world
        .get_resource::<GpxReady>()
        .ok_or("nothing imported yet (host.gpx pick)")?;
    let parts = ready
        .import
        .import
        .cut
        .as_ref()
        .map_or(0, |c| c.parts.len());
    if parts < 2 {
        return Err("this GPX does not leave the built world and come back".into());
    }
    let now = ready.request.opts.gap;
    let choice = match how {
        "next" => now.step(parts, true),
        "prev" => now.step(parts, false),
        w => GapChoice::parse(w)
            .ok_or_else(|| format!("{w:?}: ride-on, end, part N, next or prev"))?,
    };
    if let GapChoice::Part(k) = choice
        && k >= parts
    {
        return Err(format!("this GPX has {parts} parts in the built world"));
    }
    if choice == now {
        return Ok(format!("after a gap: {} already", choice.label(parts)));
    }
    let ready = world.remove_resource::<GpxReady>().expect("checked");
    let mut request = ready.request;
    request.opts.gap = choice;
    request.specs = vec![ready.spec];
    request.opts.name = Some(ready.import.import.name.clone());
    spawn(world, request)?;
    Ok(format!(
        "after a gap: {}; importing again",
        choice.label(parts)
    ))
}

/// `host.gpx cancel`.
fn cancel(world: &mut World) {
    world.remove_resource::<GpxJob>();
    world.remove_resource::<GpxReady>();
    set_state(world, GpxHostState::Idle);
}

/// `host.gpx host`: saved into the routes, chosen for the hosted ride.
fn host(world: &mut World) -> Result<String, String> {
    if world.contains_resource::<GpxJob>() {
        return Err("the GPX is still being imported".into());
    }
    let ready = world
        .get_resource::<GpxReady>()
        .ok_or("nothing imported yet (host.gpx pick)")?;
    let dir = match &ready.request.into {
        Some(d) => d.clone(),
        None => super::user_routes_dir(world).ok_or("no data directory for routes")?,
    };
    let (path, _) =
        super::save_grid_import(&dir, &ready.import, ready.request.opts.trim_near_home)?;
    let name = ready.import.import.name.clone();
    let spec = ready.spec.clone();
    // The host's own route list has it now (Navi -> Routes).
    super::refresh_catalog(world);
    let worlds = super::host::host_worlds(world);
    let n = super::host::find_world(&worlds, &spec).ok_or_else(|| {
        format!("the grid {spec} is not among the worlds to host on (World -> Change world)")
    })?;
    let file = path.display().to_string();
    world
        .resource_mut::<HostPlanState>()
        .0
        .set_imported(n, &name, &file);
    world.remove_resource::<GpxReady>();
    set_state(world, GpxHostState::Idle);
    Ok(format!(
        "host route: {name} (saved as {}); everyone who joins gets it with its off-road parts",
        file_label(&path)
    ))
}

/// `host.gpx status`.
fn status(world: &World) -> String {
    let empty = GpxHostMenu::default();
    let s = world.get_resource::<GpxHostMenu>().unwrap_or(&empty);
    match &s.0 {
        GpxHostState::Idle => "no GPX import (host.gpx pick)".into(),
        GpxHostState::Picking => "choosing a GPX file".into(),
        GpxHostState::Importing { file, done, wanted } => format!(
            "importing {file}: {}",
            ocw_client::gpx_host::progress(*done, *wanted)
        ),
        GpxHostState::Failed { file, why } => format!("not imported {file}: {why}"),
        GpxHostState::Ready(p) => format!("ready: {}\n{}", p.name, p.lines().join("\n")),
    }
}

/// The route of the last shared ride this app joined (spec 2.7 G5 (b):
/// joiners may save the route after the ride): the copy the join kept in
/// `<routes>/joined/`, and where *Save this route* put it.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct LastSharedRoute {
    pub joined: Option<PathBuf>,
    pub saved: Option<PathBuf>,
}

/// What Navi → Routes offers of it: the route's name and whether it is
/// saved already.
#[derive(Debug, Clone, PartialEq)]
pub struct SharedRouteRow {
    pub name: String,
    pub saved: bool,
}

/// The row of Navi → Routes, from [`LastSharedRoute`].
pub fn shared_route_row(world: &World) -> Option<SharedRouteRow> {
    let last = world.get_resource::<LastSharedRoute>()?;
    let joined = last.joined.as_ref()?;
    let text = std::fs::read_to_string(joined).ok()?;
    let (route, _) = ocw_world::GraphRoute::parse(&text).ok()?;
    Some(SharedRouteRow {
        name: route.name,
        saved: last.saved.is_some(),
    })
}

/// Remembers the route a shared ride rides from the server's text (the
/// join keeps it in `<routes>/joined/`): it stays after the ride.
pub fn track_shared_route(
    world: &mut World,
    mut seen: Local<Option<(super::choice::RideChoice, bool)>>,
) {
    let Some(cur) = world.get_resource::<super::CurrentRide>() else {
        return;
    };
    let now = (
        cur.choice.clone(),
        world.resource::<crate::Args>().server.is_some(),
    );
    if seen.as_ref() == Some(&now) {
        return;
    }
    *seen = Some(now);
    let super::choice::RideChoice::World {
        mode: super::choice::WorldMode::Route(r),
        ..
    } = &cur.choice
    else {
        return;
    };
    let path = PathBuf::from(r);
    let Some(joined) = super::user_routes_dir(world).map(|d| d.join("joined")) else {
        return;
    };
    if world.resource::<crate::Args>().server.is_none() || path.parent() != Some(joined.as_path()) {
        return;
    }
    let mut last = world.get_resource_or_insert_with(LastSharedRoute::default);
    if last.joined.as_ref() != Some(&path) {
        *last = LastSharedRoute {
            joined: Some(path),
            saved: None,
        };
    }
}

/// `ride.save-route [--name N] [--into DIR]` (spec 2.7 G5 (b)): the route
/// of the last shared ride saved as `NAME.ocw-graph-route` in the user's
/// routes – the host's text with its off-road steps and its world line
/// (`# gpx-world`); the GPX it came from only when this app has it beside
/// the joined copy (the host keeps it: G3).
pub fn save_shared_route(
    world: &mut World,
    name: Option<&str>,
    into: Option<PathBuf>,
) -> Result<String, String> {
    let last = world
        .get_resource::<LastSharedRoute>()
        .cloned()
        .unwrap_or_default();
    let joined = last
        .joined
        .ok_or("no route from a shared ride to save (join a ride the host rides on a route)")?;
    let text =
        std::fs::read_to_string(&joined).map_err(|e| format!("{}: {e}", joined.display()))?;
    let (route, _) = ocw_world::GraphRoute::parse(&text).map_err(|e| e.to_string())?;
    let name = name
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map_or(route.name.clone(), str::to_owned);
    let mut text = ocw_world::gpx_import::rename_route_text(&text, &name);
    let dir = match into {
        Some(d) => d,
        None => super::user_routes_dir(world).ok_or("no data directory for routes")?,
    };
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = super::catalog::route_file_name(&dir, &name);
    // The source GPX only if this app has it (beside the joined copy).
    let have = joined.with_extension("source.gpx");
    let mut with_gpx = false;
    if have.is_file()
        && let Some((world_id, version, fingerprint)) = ocw_world::gpx_import::origin_world(&text)
    {
        let gpx_path = path.with_extension("source.gpx");
        std::fs::copy(&have, &gpx_path).map_err(|e| format!("{}: {e}", gpx_path.display()))?;
        let origin = ocw_world::gpx_import::RouteOrigin {
            gpx_file: file_label(&gpx_path),
            world: world_id,
            version,
            fingerprint,
            trim_near_home: !text.lines().any(|l| l == "# gpx-trim no"),
            gap: ocw_world::gpx_import::gap_of(&text),
        };
        text = origin.put_into(&text);
        with_gpx = true;
    }
    std::fs::write(&path, &text).map_err(|e| format!("{}: {e}", path.display()))?;
    world
        .get_resource_or_insert_with(LastSharedRoute::default)
        .saved = Some(path.clone());
    super::refresh_catalog(world);
    Ok(format!(
        "saved the ride's route {name} as {}{} (Navi -> Routes)",
        file_label(&path),
        if with_gpx { " with its GPX" } else { "" }
    ))
}

/// Registers `ride.save-route` and the system that remembers the route.
pub fn build_save(app: &mut App) {
    app.init_resource::<LastSharedRoute>()
        .add_systems(Update, track_shared_route);
    app.console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("ride.save-route")
            .about("Save the route of the shared ride you joined as your route (Navi -> Routes)")
            .arg(
                Arg::new("name")
                    .long("name")
                    .help("The route's name (default: the host's)"),
            )
            .arg(
                Arg::new("into")
                    .long("into")
                    .value_parser(value_parser!(PathBuf))
                    .help("Save into this folder (default: your routes folder)"),
            ),
        |world, m| {
            save_shared_route(
                world,
                m.get_one::<String>("name").map(String::as_str),
                m.get_one::<PathBuf>("into").cloned(),
            )
        },
    ));
}
