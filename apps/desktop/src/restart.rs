//! R (and the console command `reset`): start the whole app again, as at
//! program start, with the same command line: a new session, a new start
//! point, devices reconnected, camera and modes back to their defaults.
//! `surface`'s adapter check restarts the app the same way.
//!
//! The app exits normally first (the ride is saved, devices are shut down,
//! see `recording` and `devices`), then `main` starts a fresh one of the
//! same executable **in the foreground** (spec 3.2 *Launch and restart*,
//! user 2026-11-29: "stay open in foreground, do not fork in background"):
//!
//! - **Unix:** `exec` replaces the process: the process id stays (the
//!   shell's job, Ctrl+C, the terminal and the kiosk, which watches the
//!   id, all keep it).
//! - **Elsewhere (Windows):** no `exec`, so the old process starts the new
//!   one, **waits** for it and exits with its exit code: the shell gets
//!   its prompt back only when the app quits. The child shares the console
//!   (logs, Ctrl+C reach it), and a kill-on-close job object ends it when
//!   the waiting parent is killed (the kiosk's stop): no orphan.
//!
//! On a shared ride (joined, `--server`, hosted) the server owns the ride:
//! R asks it to restart the ride at its start place (spec 6.1 *Restart on
//! a server*, `ride::restart_shared`); the app stays, the ride so far is
//! saved and a new recording starts when the server has done it.

use std::sync::atomic::{AtomicBool, Ordering};

use bevy::prelude::*;
use clap::Command;
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, Permission};
use ocw_render::menu::ride_input;

static REQUESTED: AtomicBool = AtomicBool::new(false);

pub struct RestartPlugin;

impl Plugin for RestartPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            Update,
            (
                reset_key.run_if(ride_input).run_if(ocw_ui::room::in_ride),
                relaunch_test,
            ),
        )
        .console_command(ConsoleCommand::new(
            Permission::User,
            Command::new("reset").about(
                "Start everything again as at program start (key R); the ride is saved first",
            ),
            |world, _| {
                // In the start room there is no ride to restart (3.2.8).
                if ocw_ui::room::in_room(world) {
                    return Err(ocw_ui::room::NOT_RIDING.into());
                }
                // A shared ride (joined, `--server`, hosted): the
                // server owns the ride, so it restarts it at its start
                // place (spec 6.1 *Restart on a server*) – never a
                // world switch, never a local reset the server undoes.
                if crate::ride::on_shared_ride(world) {
                    return crate::ride::restart_shared(world);
                }
                // After an in-app ride switch the command line would
                // start the first ride again: restart this one in the app.
                if switched(world) {
                    return crate::ride::begin_switch(
                        world,
                        world.resource::<crate::ride::CurrentRide>().choice.clone(),
                    );
                }
                REQUESTED.store(true, Ordering::SeqCst);
                world.write_message(AppExit::Success);
                Ok("restarting".into())
            },
        ));
    }
}

/// Whether the ride was switched in the app (R then restarts it in the app).
fn switched(world: &World) -> bool {
    world
        .get_resource::<crate::ride::CurrentRide>()
        .is_some_and(|c| c.switched)
}

fn reset_key(
    input: ocw_ui::bindings::ActionInput,
    current: Option<Res<crate::ride::CurrentRide>>,
    console: Option<ResMut<ocw_render::console::ConsoleState>>,
    args: Option<Res<crate::Args>>,
    hosting: Option<Res<crate::ride::host::Hosting>>,
    mut exit: MessageWriter<AppExit>,
) {
    // On a shared ride the server restarts it (the `reset` command).
    let shared = hosting.is_some() || args.is_some_and(|a| a.server.is_some());
    // R, or the key or pad button bound to Restart (spec 3.2.5).
    if !input.just_pressed(ocw_client::bindings::Action::Restart) {
        return;
    }
    if let (Some(c), Some(mut console)) = (current, console)
        && (c.switched || shared)
    {
        info!("reset: restarting the ride in the app");
        console.queue("reset");
        return;
    }
    info!("reset: restarting the app");
    REQUESTED.store(true, Ordering::SeqCst);
    exit.write(AppExit::Success);
}

/// Ends the app to start it again at once (the OCW folder moved, spec
/// 3.2.4a: every path is read anew).
pub fn restart_app(world: &mut World) {
    info!("restarting the app");
    REQUESTED.store(true, Ordering::SeqCst);
    world.write_message(AppExit::Success);
}

/// Whether the app exited to be started again.
pub fn requested() -> bool {
    REQUESTED.load(Ordering::SeqCst)
}

/// The environment variable with the number of restarts before this start
/// (missing: the first start).
pub const LAUNCH_ENV: &str = "OCW_LAUNCH";

/// This start's number: 0 for the first, 1 after one restart, …
pub fn launch_index() -> u32 {
    parse_launch(std::env::var(LAUNCH_ENV).ok().as_deref())
}

fn parse_launch(v: Option<&str>) -> u32 {
    v.and_then(|v| v.trim().parse().ok()).unwrap_or(0)
}

/// The command that starts the app again: this executable with the same
/// arguments.
pub fn restart_command() -> std::io::Result<std::process::Command> {
    let mut c = std::process::Command::new(std::env::current_exe()?);
    c.args(std::env::args_os().skip(1));
    Ok(c)
}

/// [`restart_command`] with extra environment variables and the next
/// start's number ([`LAUNCH_ENV`]).
pub fn restart_command_with(envs: &[(&str, &str)]) -> std::io::Result<std::process::Command> {
    let mut c = restart_command()?;
    c.envs(envs.iter().copied());
    c.env(LAUNCH_ENV, (launch_index() + 1).to_string());
    #[cfg(windows)]
    if crate::winconsole::detached() {
        // Started without a console (Explorer): none for the new start
        // either (a console program would get a new console window).
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    Ok(c)
}

/// Starts the app afresh in the foreground (Unix: `exec`, same process id;
/// elsewhere: start it, wait for it and exit with its code). Returns only
/// on failure.
pub fn exec_restart() -> std::io::Error {
    exec_restart_with(&[])
}

/// [`exec_restart`] with extra environment variables (e.g. the graphics
/// adapter chosen by `surface`'s check).
pub fn exec_restart_with(envs: &[(&str, &str)]) -> std::io::Error {
    match restart_command_with(envs) {
        Ok(c) => relaunch(c),
        Err(e) => e,
    }
}

#[cfg(unix)]
fn relaunch(mut c: std::process::Command) -> std::io::Error {
    use std::os::unix::process::CommandExt;
    c.exec()
}

#[cfg(not(unix))]
fn relaunch(c: std::process::Command) -> std::io::Error {
    match run_and_wait(c) {
        Ok(code) => std::process::exit(code),
        Err(e) => e,
    }
}

/// Runs `c` in the foreground: starts it (same console and standard
/// streams), waits until it ends and returns its exit code for this
/// process to pass on. On Windows the child is in a job object that kills
/// it when this process ends first (killed, or a second Ctrl+C).
#[cfg_attr(unix, allow(dead_code))]
pub fn run_and_wait(mut c: std::process::Command) -> std::io::Result<i32> {
    let mut child = c.spawn()?;
    #[cfg(windows)]
    let _job = kill_with_parent(&child);
    let status = child.wait()?;
    Ok(exit_code(&status))
}

/// The exit code that passes `status` on: the child's own code; on Unix
/// 128 + N for a child ended by signal N (as shells report it); else 1.
pub fn exit_code(status: &std::process::ExitStatus) -> i32 {
    if let Some(code) = status.code() {
        return code;
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = status.signal() {
            return 128 + sig;
        }
    }
    1
}

/// A job object that ends `child` when this process's handle to it closes
/// (when this process ends in any way).
#[cfg(windows)]
fn kill_with_parent(child: &std::process::Child) -> Option<win32job::Job> {
    use std::os::windows::io::AsRawHandle;
    let mut info = win32job::ExtendedLimitInfo::new();
    info.limit_kill_on_job_close();
    let job = win32job::Job::create_with_limit_info(&info)
        .map_err(|e| eprintln!("restart: job object: {e:?}"))
        .ok()?;
    job.assign_process(child.as_raw_handle() as isize)
        .map_err(|e| eprintln!("restart: job object: {e:?}"))
        .ok()?;
    Some(job)
}

/// `--relaunch-test STEPS` (hidden; spec 3.2 *Launch and restart*): start
/// number N (see [`launch_index`]) does step N of the comma-separated list
/// one second after the start – `reset` (the R key's restart), `adapter`
/// (the graphics adapter check's restart, on the same adapter) or
/// `exit:CODE` (quit with that exit code); a start past the list runs
/// normally. `scripts/test-relaunch.sh` checks with it that the restarts
/// stay in the foreground.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TestStep {
    Reset,
    Adapter,
    Exit(u8),
}

/// The steps of `--relaunch-test`.
pub fn parse_test_steps(s: &str) -> Result<TestSteps, String> {
    s.split(',')
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(|t| match t {
            "reset" => Ok(TestStep::Reset),
            "adapter" => Ok(TestStep::Adapter),
            _ => t
                .strip_prefix("exit:")
                .and_then(|c| c.parse().ok())
                .map(TestStep::Exit)
                .ok_or_else(|| format!("unknown step '{t}' (reset, adapter, exit:CODE)")),
        })
        .collect::<Result<Vec<_>, _>>()
        .map(TestSteps)
}

/// The `--relaunch-test` steps, as a resource.
#[derive(Resource, Debug, Clone, PartialEq, Eq)]
pub struct TestSteps(pub Vec<TestStep>);

fn relaunch_test(
    steps: Option<Res<TestSteps>>,
    time: Res<Time<Real>>,
    info: Option<Res<bevy::render::renderer::RenderAdapterInfo>>,
    mut done: Local<bool>,
    mut exit: MessageWriter<AppExit>,
) {
    let Some(steps) = steps else {
        return;
    };
    if *done || time.elapsed_secs() < 1.0 {
        return;
    }
    let Some(step) = steps.0.get(launch_index() as usize) else {
        return;
    };
    *done = true;
    info!("relaunch test: start {} does {step:?}", launch_index());
    match step {
        TestStep::Reset => {
            REQUESTED.store(true, Ordering::SeqCst);
            exit.write(AppExit::Success);
        }
        TestStep::Adapter => {
            let adapter = info.map_or_else(|| "llvmpipe".to_string(), |i| i.name.clone());
            crate::surface::request_restart(adapter);
            exit.write(AppExit::Success);
        }
        TestStep::Exit(code) => {
            exit.write(AppExit::from_code(*code));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restarts_the_same_executable_with_the_same_arguments() {
        let c = restart_command().unwrap();
        assert_eq!(
            c.get_program(),
            std::env::current_exe().unwrap().as_os_str()
        );
        let args: Vec<_> = c.get_args().collect();
        let expected: Vec<_> = std::env::args_os().skip(1).collect();
        assert_eq!(
            args,
            expected.iter().map(|a| a.as_os_str()).collect::<Vec<_>>()
        );
    }

    #[test]
    fn the_restart_counts_the_starts_and_adds_the_environment() {
        let c = restart_command_with(&[("WGPU_ADAPTER_NAME", "llvmpipe")]).unwrap();
        let envs: Vec<_> = c.get_envs().collect();
        assert!(envs.contains(&(
            std::ffi::OsStr::new("WGPU_ADAPTER_NAME"),
            Some(std::ffi::OsStr::new("llvmpipe"))
        )));
        let next = (launch_index() + 1).to_string();
        assert!(envs.contains(&(
            std::ffi::OsStr::new(LAUNCH_ENV),
            Some(std::ffi::OsStr::new(next.as_str()))
        )));
        // The same program and arguments as without extras.
        let plain = restart_command().unwrap();
        assert_eq!(c.get_program(), plain.get_program());
        assert!(c.get_args().eq(plain.get_args()));
    }

    #[test]
    fn the_start_number_comes_from_the_environment() {
        assert_eq!(parse_launch(None), 0);
        assert_eq!(parse_launch(Some("2")), 2);
        assert_eq!(parse_launch(Some(" 3\n")), 3);
        assert_eq!(parse_launch(Some("x")), 0);
    }

    /// A shell command as a `Command` (sh on Unix, cmd on Windows).
    fn shell(unix: &str, windows: &str) -> std::process::Command {
        #[cfg(windows)]
        {
            let _ = unix;
            // cmd does not understand the C runtime's quoting: the line raw.
            use std::os::windows::process::CommandExt;
            let mut c = std::process::Command::new("cmd");
            c.arg("/C").raw_arg(windows);
            c
        }
        #[cfg(not(windows))]
        {
            let _ = windows;
            let mut c = std::process::Command::new("sh");
            c.args(["-c", unix]);
            c
        }
    }

    #[test]
    fn the_waiting_parent_passes_the_child_exit_code_on() {
        assert_eq!(run_and_wait(shell("exit 0", "exit 0")).unwrap(), 0);
        assert_eq!(run_and_wait(shell("exit 7", "exit 7")).unwrap(), 7);
        assert_eq!(run_and_wait(shell("exit 130", "exit 130")).unwrap(), 130);
    }

    #[test]
    fn the_parent_waits_until_the_child_has_ended() {
        let dir = std::env::temp_dir().join(format!("ocw-restart-wait-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let flag = dir.join("done");
        let f = flag.display().to_string();
        let c = shell(
            &format!("sleep 1; echo done > '{f}'"),
            &format!("ping -n 2 127.0.0.1 >NUL & echo done> \"{f}\""),
        );
        let t0 = std::time::Instant::now();
        assert_eq!(run_and_wait(c).unwrap(), 0);
        assert!(t0.elapsed() >= std::time::Duration::from_millis(900));
        assert!(flag.exists(), "returned before the child ended");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_child_ended_by_a_signal_gives_128_plus_the_signal() {
        assert_eq!(run_and_wait(shell("kill -TERM $$", "")).unwrap(), 128 + 15);
    }

    #[test]
    fn a_missing_program_is_an_error_not_an_exit() {
        let c = std::process::Command::new("ocw-no-such-program-for-the-restart-test");
        assert!(run_and_wait(c).is_err());
        // The relaunch returns its error (main logs it and exits).
        let c = std::process::Command::new("ocw-no-such-program-for-the-restart-test");
        assert_eq!(relaunch(c).kind(), std::io::ErrorKind::NotFound);
    }

    #[test]
    fn relaunch_test_steps_parse() {
        assert_eq!(
            parse_test_steps("adapter, reset,exit:7"),
            Ok(TestSteps(vec![
                TestStep::Adapter,
                TestStep::Reset,
                TestStep::Exit(7)
            ]))
        );
        assert_eq!(parse_test_steps(""), Ok(TestSteps(vec![])));
        assert!(parse_test_steps("exit:x").is_err());
        assert!(parse_test_steps("fork").is_err());
    }

    #[test]
    fn r_requests_a_restart_through_the_normal_exit() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_message::<AppExit>()
            .init_resource::<ButtonInput<KeyCode>>()
            .add_systems(Update, reset_key.run_if(ride_input));
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::KeyR);
        app.update();
        assert!(requested());
        let exits = app.world().resource::<Messages<AppExit>>();
        assert_eq!(exits.len(), 1);
    }

    #[test]
    fn r_is_ignored_while_the_menu_or_the_console_is_open() {
        use ocw_render::menu::InputContext;
        for context in [InputContext::Menu, InputContext::Console] {
            let mut app = App::new();
            app.add_plugins(MinimalPlugins)
                .add_message::<AppExit>()
                .init_resource::<ButtonInput<KeyCode>>()
                .insert_resource(context)
                .add_systems(Update, reset_key.run_if(ride_input));
            app.world_mut()
                .resource_mut::<ButtonInput<KeyCode>>()
                .press(KeyCode::KeyR);
            app.update();
            let exits = app.world().resource::<Messages<AppExit>>();
            assert!(exits.is_empty(), "{context:?}");
        }
    }

    #[test]
    fn after_a_ride_switch_r_restarts_the_ride_in_the_app() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, ocw_render::console::ConsoleCorePlugin))
            .add_message::<AppExit>()
            .init_resource::<ButtonInput<KeyCode>>()
            .insert_resource(crate::ride::CurrentRide {
                choice: crate::ride::choice::RideChoice::TestRoute("loop".into()),
                world: None,
                switched: true,
            })
            .add_systems(Update, reset_key.run_if(ride_input));
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::KeyR);
        app.update();
        // The console's `reset`, which then switches to the same ride.
        assert!(app.world().resource::<Messages<AppExit>>().is_empty());
        app.update();
        let console = app.world().resource::<ocw_render::console::ConsoleState>();
        assert!(
            console.log().iter().any(|l| l == "> reset"),
            "{:?}",
            console.log()
        );
    }
}
