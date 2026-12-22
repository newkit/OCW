//! VR in the desktop app (spec §14 Phase 11, X1): the headset as a
//! viewing device of the ride. `--vr` (or the setting `vr.enabled`, the
//! Graphics page's switch) starts an OpenXR session before the renderer
//! (the `vr` build: `cargo build -p ocw-desktop --features vr`); without a
//! runtime or headset – or in a build without VR – the app runs as before
//! and says why. `--vr-sim` renders both eyes from a simulated head on the
//! monitor (no headset, any build: screenshots, tests).
//!
//! Riding stays on the trainer, the keyboard and the gamepad – the Touch
//! controllers are one more gamepad (v4.68). All ride information is on
//! the bike computer on the bar (no floating panel). The console's `vr
//! status | recentre | mirror [eye|both|chase] | reconnect | computer size
//! PERCENT | computer tilt DEG | look-down DEG`; `C` or both grips held
//! recentre. The app's log is on a panel in the headset when asked for
//! (`ocw_ui::vr_log`, as in the browser's VR: hold the right stick's click,
//! Settings → Display → HUD → VR headset → VR log, or `vr.log`).

use bevy::prelude::*;
use clap::{Arg, Command};
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, ConsoleState, Permission};
use ocw_render::vr::{PcVrPlugin, VrConfig, VrMirror, VrSession, VrState};
use ocw_ui::vr_log::{VrLogPlugin, VrLogSource};

use crate::Args;
#[cfg(any(test, feature = "vr"))]
use ocw_xr::runtime::{Os, Probe, Resolved, RuntimeChoice};

/// The runtime manifest the OpenXR start sets for this process
/// (`vr.runtime` / `--vr-runtime`, 11E Q18 (b)), and what to log.
#[cfg(any(test, feature = "vr"))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeStart {
    /// `XR_RUNTIME_JSON` for the OpenXR start (`None`: the loader's own).
    pub json: Option<std::path::PathBuf>,
    pub note: Option<String>,
}

/// Which runtime a `--vr` start uses (the test seam before OpenXR):
/// an error is the message of the VR-unavailable path.
#[cfg(any(test, feature = "vr"))]
pub fn runtime_for_start(args: &Args, probe: &Probe) -> Result<RuntimeStart, String> {
    let choice = RuntimeChoice::parse(&args.vr_runtime);
    match ocw_xr::runtime::resolve(&choice, probe).map_err(|e| e.to_string())? {
        Resolved::System => Ok(RuntimeStart {
            json: None,
            note: None,
        }),
        Resolved::FromEnv(p) => Ok(RuntimeStart {
            json: None,
            note: (choice != RuntimeChoice::System).then(|| {
                format!(
                    "VR: XR_RUNTIME_JSON={} from the environment wins over vr.runtime = {}",
                    p.display(),
                    choice.name()
                )
            }),
        }),
        Resolved::Use(p) => Ok(RuntimeStart {
            note: Some(format!(
                "VR: runtime {} ({}) for this app only",
                choice.name(),
                p.display()
            )),
            json: Some(p),
        }),
    }
}

/// What [`prepare`] found.
pub enum Start {
    Off,
    /// `--vr-sim`.
    Sim,
    /// A headset, booted.
    #[cfg(feature = "vr")]
    Headset(Box<ocw_render::vr::openxr::Boot>),
    /// VR was asked for and cannot run: why.
    Unavailable(String),
}

/// Before the app is built: boots OpenXR when VR is wanted.
pub fn prepare(args: &Args) -> Start {
    if args.vr_sim {
        return Start::Sim;
    }
    if !args.vr {
        return Start::Off;
    }
    #[cfg(feature = "vr")]
    {
        let env = |k: &str| std::env::var(k).ok();
        let exists = |p: &std::path::Path| p.is_file();
        let probe = Probe {
            env: &env,
            exists: &exists,
            os: Os::current(),
        };
        let runtime_json = match runtime_for_start(args, &probe) {
            Ok(r) => {
                if let Some(note) = &r.note {
                    eprintln!("{note}");
                    info!("{note}");
                }
                r.json
            }
            Err(why) => return Start::Unavailable(format!("VR is off: {why}")),
        };
        let opts = ocw_render::vr::openxr::BootOptions {
            render_scale: args.vr_render_scale.clamp(0.5, 1.5),
            runtime_json,
            ..Default::default()
        };
        match ocw_render::vr::openxr::boot(&opts) {
            Ok(b) => {
                // Before the app (and its logger) exists: print it too.
                let msg = format!("VR: {}", ocw_render::vr::openxr::describe(&b.info));
                eprintln!("{msg}");
                info!("{msg}");
                Start::Headset(Box::new(b))
            }
            Err(e) => Start::Unavailable(format!("VR is off: {e}")),
        }
    }
    #[cfg(not(feature = "vr"))]
    Start::Unavailable(format!("VR is off: {}", ocw_xr::session::XrError::NotBuilt))
}

impl Start {
    /// The renderer for a headset: Bevy draws with the device OpenXR made.
    pub fn render_plugin(&mut self) -> Option<bevy::render::RenderPlugin> {
        #[cfg(feature = "vr")]
        if let Start::Headset(b) = self {
            return Some(bevy::render::RenderPlugin {
                render_creation: std::mem::take(&mut b.creation),
                ..default()
            });
        }
        None
    }

    /// The headset's refresh (Hz): the render distance's frame-rate
    /// target in a headset session (spec §14 Phase 10, 10G).
    pub fn headset_hz(&self) -> Option<f64> {
        #[cfg(feature = "vr")]
        if let Start::Headset(b) = self {
            return b.info.refresh_hz.map(f64::from);
        }
        None
    }

    /// A headset paces the frames (`xrWaitFrame`), not the monitor.
    pub fn paced_by_headset(&self) -> bool {
        #[cfg(feature = "vr")]
        if matches!(self, Start::Headset(_)) {
            return true;
        }
        false
    }
}

/// Why VR does not run (the message on the monitor).
#[derive(Resource, Debug, Clone)]
pub struct VrUnavailable(pub String);

/// After the app's plugins: the VR plugins and the console command;
/// `look_down_deg`: `--vr-look-down`; `sim_eye`: `--vr-sim-eye`.
pub fn add(app: &mut App, start: Start, look_down_deg: f32, sim_eye: Option<UVec2>) {
    register_console(app);
    let running = !matches!(start, Start::Off | Start::Unavailable(_));
    match start {
        Start::Off => {}
        Start::Sim => {
            let cfg = sim_eye.map_or_else(VrConfig::sim, VrConfig::sim_with_eye);
            app.insert_resource(cfg).add_plugins(PcVrPlugin);
            // Both eyes on the monitor, unless the setting says otherwise.
            app.insert_resource(VrMirror::Both);
            vr_quality(app);
            vr_log(app);
        }
        #[cfg(feature = "vr")]
        Start::Headset(b) => {
            let b = *b;
            app.insert_resource(VrConfig {
                mode: ocw_render::vr::VrMode::Headset,
                eye_px: UVec2::new(b.info.eye_px.0, b.info.eye_px.1),
                format: ocw_xr_openxr::vulkan::wgpu_format(b.info.format),
                ..VrConfig::sim()
            })
            .add_plugins((PcVrPlugin, b.plugin));
            vr_quality(app);
            vr_log(app);
        }
        Start::Unavailable(why) => {
            eprintln!("{why}");
            warn!("{why}");
            app.insert_resource(VrUnavailable(why))
                .add_systems(Startup, show_unavailable)
                .add_systems(Update, fade_unavailable);
        }
    }
    if running && look_down_deg != 0.0 {
        app.world_mut().resource_mut::<VrState>().look_down_deg = look_down_deg.clamp(-90.0, 90.0);
    }
}

/// The log on a panel in the headset (spec 14I *The log in VR*), the
/// browser's, fed from the app's own log.
fn vr_log(app: &mut App) {
    app.add_plugins(VrLogPlugin)
        .insert_resource(VrLogSource(ocw_ui::log_ring::tail));
}

/// `display.quality auto` is the `vr` preset while VR runs (a PC headset:
/// `XrHeadset::Pc`; WebXR's Quest 1 has its own `quest1`).
fn vr_quality(app: &mut App) {
    app.insert_resource(ocw_ui::quality::QualityContext {
        xr: Some(ocw_client::quality::XrHeadset::Pc),
        ..default()
    });
}

pub(crate) fn register_console(app: &mut App) {
    app.console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("vr")
            .about("VR (spec §14 Phase 11): status, recentre (key C, both grips), mirror [eye|both|chase] (what the monitor shows), reconnect, computer size PERCENT | tilt DEG (the bike computer), look-down DEG [NEARER] (screenshots: the view turned down, leaning in by NEARER m), pads on|off (--vr-sim: controllers at rest, for the VR pages' controls), aim U V|off (--vr-sim: the laser pointer of a simulated right hand at the menu panel's U V, 0–1 from the top left), trigger VALUE (--vr-sim: the right trigger, 0–1)")
            .arg(
                Arg::new("action")
                    .value_parser([
                        "status",
                        "recentre",
                        "mirror",
                        "reconnect",
                        "computer",
                        "look-down",
                        "pads",
                        "aim",
                        "trigger",
                    ])
                    .default_value("status"),
            )
            .arg(Arg::new("value"))
            .arg(Arg::new("amount").allow_hyphen_values(true)),
        |world, m| {
            let action = m.get_one::<String>("action").map_or("status", String::as_str);
            let value = m.get_one::<String>("value").map(String::as_str);
            let amount = m.get_one::<String>("amount").map(String::as_str);
            match action {
                // Shared with the browser's `vr computer` (WebXR).
                "computer" => ocw_render::vr::computer::command(world, value, amount),
                "look-down" => look_down_command(world, value, amount),
                "aim" | "trigger" => pointer_command(world, action, value, amount),
                _ => vr_command(world, action, value),
            }
        },
    ));
}

/// `vr aim U V | off`, `vr trigger VALUE` (`--vr-sim`): the laser pointer
/// of a simulated right hand (spec 14I stage 2) – aimed at a point of the
/// menu's panel, its trigger pulled – for screenshots and tests.
fn pointer_command(
    world: &mut World,
    action: &str,
    value: Option<&str>,
    amount: Option<&str>,
) -> Result<String, String> {
    let sim = world
        .get_resource::<VrConfig>()
        .is_some_and(|c| c.mode == ocw_render::vr::VrMode::Sim);
    if !sim {
        return Err("only with --vr-sim (a headset has its own hands)".into());
    }
    use ocw_xr::controllers::{ControllerState, Input, InputValue};
    world.init_resource::<ocw_render::vr::pointer::VrPointer>();
    let mut c = world
        .resource::<VrSession>()
        .controllers
        .unwrap_or_else(|| ControllerState::at_rest(true));
    let said = if action == "aim" {
        let uv = match (value, amount) {
            (Some("off"), _) => None,
            (Some(u), Some(v)) => {
                let f = |x: &str| {
                    x.parse::<f32>()
                        .ok()
                        .filter(|x| (0.0..=1.0).contains(x))
                        .ok_or("U and V: 0 to 1 (from the panel's top left)")
                };
                Some([f(u)?, f(v)?])
            }
            _ => return Err("vr aim U V (0 to 1) or vr aim off".into()),
        };
        world
            .resource_mut::<ocw_render::vr::pointer::VrPointer>()
            .sim_uv = uv;
        match uv {
            Some([u, v]) => format!("the right hand aims at the menu panel's ({u:.2}, {v:.2})"),
            None => "the simulated hand rests".into(),
        }
    } else {
        let v: f32 = value
            .unwrap_or("1")
            .parse()
            .map_err(|_| "the trigger: 0 to 1")?;
        let v = v.clamp(0.0, 1.0);
        c.set(Input::RightTrigger, InputValue::Value(v));
        format!("right trigger {v:.2}")
    };
    world.resource_mut::<VrSession>().controllers = Some(c);
    Ok(said)
}

/// `vr look-down DEG [NEARER]`: the view turned down, and leaning in by
/// NEARER metres (screenshots of the bike computer).
fn look_down_command(
    world: &mut World,
    value: Option<&str>,
    nearer: Option<&str>,
) -> Result<String, String> {
    let Some(mut state) = world.get_resource_mut::<VrState>() else {
        return Ok("VR is off".into());
    };
    if let Some(v) = value {
        let deg: f32 = v.trim_end_matches('°').parse().map_err(|_| "degrees")?;
        state.look_down_deg = deg.clamp(-90.0, 90.0);
        state.look_nearer_m = nearer
            .map_or(Ok(0.0), str::parse::<f32>)
            .map_err(|_| "metres nearer")?
            .clamp(0.0, 1.0);
    }
    Ok(format!(
        "looking down {:.0}° (0: the head as tracked)",
        state.look_down_deg
    ))
}

fn vr_command(world: &mut World, action: &str, value: Option<&str>) -> Result<String, String> {
    let running = world.contains_resource::<VrConfig>();
    if !running {
        let why = world
            .get_resource::<VrUnavailable>()
            .map(|u| u.0.clone())
            .unwrap_or_else(|| {
                "VR is off: start with --vr (or set vr.enabled on and restart), or --vr-sim".into()
            });
        return match action {
            "reconnect" if world.contains_resource::<VrUnavailable>() => {
                world.resource_mut::<ConsoleState>().queue("reset");
                Ok("restarting to connect the headset".into())
            }
            // The setting is saved; it applies when VR runs.
            "mirror" if value.is_some() => {
                let v = value.unwrap_or_default();
                VrMirror::parse(v).ok_or("eye, both or chase")?;
                Ok(format!("mirror: {v} (when VR runs)"))
            }
            _ => Ok(why),
        };
    }
    match action {
        "status" => {
            let cfg = world.resource::<VrConfig>().clone();
            let mirror = *world.resource::<VrMirror>();
            let pads = world
                .get_resource::<VrSession>()
                .and_then(|s| s.controllers);
            let pointer = world
                .get_resource::<ocw_render::vr::pointer::VrPointer>()
                .map(|p| format!("\n  laser pointer: {}", p.line()))
                .unwrap_or_default();
            Ok(world
                .resource::<VrState>()
                .status(&cfg, mirror, pads.as_ref())
                + &pointer)
        }
        // --vr-sim: controllers at rest (no headset writes them), so the
        // VR pages show their controller hints (screenshots, spec 14I).
        "pads" => {
            if world.resource::<VrConfig>().mode != ocw_render::vr::VrMode::Sim {
                return Err("only with --vr-sim (a headset has its own)".into());
            }
            let on = !matches!(value, Some("off"));
            world.resource_mut::<VrSession>().controllers =
                on.then(|| ocw_xr::controllers::ControllerState::at_rest(true));
            Ok(format!(
                "simulated controllers {}",
                if on { "on (at rest)" } else { "off" }
            ))
        }
        "recentre" => {
            world.resource_mut::<VrSession>().recentre_now = true;
            Ok("recentred: the head is the rider's eye on the bike now".into())
        }
        "mirror" => {
            let Some(v) = value else {
                return Ok(format!("mirror: {}", world.resource::<VrMirror>().name()));
            };
            let m = VrMirror::parse(v).ok_or("eye, both or chase")?;
            world.insert_resource(m);
            Ok(format!("mirror: {}", m.name()))
        }
        "reconnect" => {
            let lost_for_good = world
                .resource::<VrState>()
                .session
                .as_ref()
                .is_some_and(|s| {
                    matches!(s.phase(), ocw_xr::session::Phase::Lost { restart: true })
                });
            if lost_for_good {
                world.resource_mut::<ConsoleState>().queue("reset");
                Ok("restarting to connect the headset again".into())
            } else {
                Ok("the session reconnects by itself (every 2 s while lost)".into())
            }
        }
        _ => Err("status, recentre, mirror, reconnect or pads".into()),
    }
}

#[derive(Component)]
struct UnavailableNote(f32);

/// How long the message stays (s).
const NOTE_S: f32 = 20.0;

fn show_unavailable(mut commands: Commands, why: Res<VrUnavailable>) {
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                top: px(48),
                left: percent(10),
                right: percent(10),
                padding: UiRect::axes(px(14), px(8)),
                border_radius: BorderRadius::all(px(6)),
                justify_content: JustifyContent::Center,
                ..default()
            },
            BackgroundColor(Color::srgba(0.35, 0.05, 0.05, 0.8)),
            UnavailableNote(NOTE_S),
        ))
        .with_child((
            Text::new(why.0.clone()),
            TextFont {
                font_size: 17.0.into(),
                ..default()
            },
            TextColor(Color::srgb(1.0, 0.95, 0.9)),
        ));
}

fn fade_unavailable(
    mut commands: Commands,
    time: Res<Time>,
    mut notes: Query<(Entity, &mut UnavailableNote)>,
) {
    for (e, mut n) in &mut notes {
        n.0 -= time.delta_secs();
        if n.0 <= 0.0 {
            commands.entity(e).despawn();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use ocw_render::console::ConsoleCorePlugin;

    fn app(start: Start) -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, ConsoleCorePlugin));
        add(&mut app, start, 0.0, None);
        app
    }

    fn run(app: &mut App, line: &str) -> String {
        app.world_mut().resource_mut::<ConsoleState>().queue(line);
        app.update();
        let log = app.world().resource::<ConsoleState>().log().to_vec();
        let at = log.iter().rposition(|l| l == &format!("> {line}")).unwrap();
        log[at + 1..].join("\n")
    }

    /// 11E Q18 (b): a plain `--vr` start with `vr.runtime = wivrn` in the
    /// settings file finds WiVRn's Flatpak manifest in the home folder and
    /// hands it to the OpenXR start; `--vr-runtime` and `XR_RUNTIME_JSON`
    /// win; a missing runtime is a message, not a crash.
    #[test]
    fn a_vr_start_with_vr_runtime_wivrn_uses_the_manifest_in_home() {
        use clap::{CommandFactory, FromArgMatches};
        use std::path::Path;
        let dir = std::env::temp_dir().join(format!("ocw-vr-runtime-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let home = dir.join("home");
        let manifest = home.join(
            ".local/share/flatpak/app/io.github.wivrn.wivrn/current/active/files/share/openxr/1/openxr_wivrn.json",
        );
        std::fs::create_dir_all(manifest.parent().unwrap()).unwrap();
        std::fs::write(&manifest, "{}").unwrap();
        let file = dir.join("ocw.toml");
        std::fs::write(&file, "[settings.vr]\nruntime = \"wivrn\"\n").unwrap();
        let f = file.to_str().unwrap();
        let start = |extra: &[&str]| {
            let mut argv = vec!["ocw-desktop", "--vr", "--settings-file", f];
            argv.extend_from_slice(extra);
            let matches = Args::command().try_get_matches_from(argv).unwrap();
            let mut args = Args::from_arg_matches(&matches).unwrap();
            let loaded = crate::settings::load(&mut args, &matches);
            assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
            args
        };
        let home_s = home.to_string_lossy().into_owned();
        // Only the fake tree (a real install on the machine is not seen).
        let exists = |p: &Path| p.starts_with(&dir) && p.is_file();
        let plain = |k: &str| (k == "HOME").then(|| home_s.clone());
        let probe = |env: &dyn Fn(&str) -> Option<String>| {
            let args = start(&[]);
            assert!(args.vr);
            assert_eq!(args.vr_runtime, "wivrn");
            runtime_for_start(
                &args,
                &Probe {
                    env,
                    exists: &exists,
                    os: Os::Linux,
                },
            )
        };
        let r = probe(&plain).unwrap();
        assert_eq!(r.json.as_deref(), Some(manifest.as_path()));
        assert!(r.note.unwrap().contains("wivrn"));
        // XR_RUNTIME_JSON in the environment wins: nothing set.
        let with_env = |k: &str| match k {
            "HOME" => Some(home_s.clone()),
            "XR_RUNTIME_JSON" => Some("/opt/xr/openxr_other.json".into()),
            _ => None,
        };
        let r = probe(&with_env).unwrap();
        assert_eq!(r.json, None);
        assert!(r.note.unwrap().contains("wins over vr.runtime = wivrn"));
        // `--vr-runtime` on the command line wins over the file.
        let args = start(&["--vr-runtime", "system"]);
        assert_eq!(args.vr_runtime, "system");
        let p = Probe {
            env: &plain,
            exists: &exists,
            os: Os::Linux,
        };
        assert_eq!(
            runtime_for_start(&args, &p),
            Ok(RuntimeStart {
                json: None,
                note: None
            })
        );
        // Not installed: the message says where it looked and how to install.
        let args = start(&["--vr-runtime", "monado"]);
        let why = runtime_for_start(&args, &p).unwrap_err();
        assert!(why.contains("Monado is not installed"), "{why}");
        std::fs::remove_file(&manifest).unwrap();
        let why = probe(&plain).unwrap_err();
        assert!(why.contains("make deps-vr-wivrn"), "{why}");
        // Compare with `/` only: on Windows the probe joins its path parts
        // with `\\` while the test's path keeps the `/` of its one literal.
        let slashes = |s: &str| s.replace('\\', "/");
        assert!(
            slashes(&why).contains(&slashes(&manifest.display().to_string())),
            "{why}"
        );
        // Windows / macOS: Linux only.
        let args = start(&[]);
        let p = Probe {
            env: &plain,
            exists: &exists,
            os: Os::Windows,
        };
        assert!(
            runtime_for_start(&args, &p)
                .unwrap_err()
                .contains("Linux only")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn vr_is_off_unless_asked_for() {
        let a = Args::parse_from(["ocw-desktop"]);
        assert!(matches!(prepare(&a), Start::Off));
        let a = Args::parse_from(["ocw-desktop", "--vr-sim"]);
        assert!(matches!(prepare(&a), Start::Sim));
        assert!(Args::try_parse_from(["ocw-desktop", "--vr", "--vr-sim"]).is_err());
    }

    /// No runtime on the build machines (and no VR in the plain build):
    /// `--vr` gives a message and the app runs on.
    #[test]
    fn without_a_runtime_the_app_runs_with_a_message() {
        let a = Args::parse_from(["ocw-desktop", "--vr"]);
        let mut start = prepare(&a);
        match &start {
            Start::Unavailable(why) => {
                assert!(why.starts_with("VR is off: "), "{why}");
                if cfg!(not(feature = "vr")) {
                    assert!(why.contains("--features vr"), "{why}");
                }
            }
            // A machine with a runtime and a headset (not the build machines).
            _ => return,
        }
        assert!(start.render_plugin().is_none());
        assert!(!start.paced_by_headset());
        let mut app = app(start);
        app.update();
        assert!(app.world().contains_resource::<VrUnavailable>());
        let s = run(&mut app, "vr status");
        assert!(s.starts_with("VR is off: "), "{s}");
        let s = run(&mut app, "vr mirror both");
        assert!(s.contains("when VR runs"), "{s}");
    }

    #[test]
    fn console_commands_without_vr() {
        let mut app = app(Start::Off);
        let s = run(&mut app, "vr");
        assert!(s.contains("start with --vr"), "{s}");
        let s = run(&mut app, "vr recentre");
        assert!(s.contains("--vr-sim"), "{s}");
    }

    #[test]
    fn console_commands_with_the_simulated_head() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, ConsoleCorePlugin));
        register_console(&mut app);
        app.insert_resource(VrConfig::sim())
            .init_resource::<VrState>()
            .init_resource::<VrSession>()
            .insert_resource(VrMirror::Both);
        let s = run(&mut app, "vr status");
        assert!(s.contains("simulated head"), "{s}");
        let s = run(&mut app, "vr mirror chase");
        assert_eq!(s, "mirror: chase");
        assert_eq!(*app.world().resource::<VrMirror>(), VrMirror::Chase);
        let s = run(&mut app, "vr mirror");
        assert_eq!(s, "mirror: chase");
        run(&mut app, "vr recentre");
        assert!(app.world().resource::<VrSession>().recentre_now);
        let s = run(&mut app, "vr reconnect");
        assert!(s.contains("reconnects by itself"), "{s}");
        let s = run(&mut app, "vr look-down 40");
        assert!(s.contains("40°"), "{s}");
        assert_eq!(app.world().resource::<VrState>().look_down_deg, 40.0);
        let s = run(&mut app, "vr look-down 0");
        assert!(s.contains(" 0°"), "{s}");
        // 14I: simulated controllers at rest for the VR pages' hints.
        run(&mut app, "vr pads on");
        let c = app.world().resource::<VrSession>().controllers;
        assert!(c.is_some_and(|c| c.active));
        run(&mut app, "vr pads off");
        assert!(app.world().resource::<VrSession>().controllers.is_none());
        // 14I stage 2: the simulated hand's laser pointer and trigger.
        let s = run(&mut app, "vr aim 0.7 0.3");
        assert!(s.contains("(0.70, 0.30)"), "{s}");
        assert_eq!(
            app.world()
                .resource::<ocw_render::vr::pointer::VrPointer>()
                .sim_uv,
            Some([0.7, 0.3])
        );
        assert!(app.world().resource::<VrSession>().controllers.is_some());
        let s = run(&mut app, "vr trigger 0.8");
        assert!(s.contains("0.80"), "{s}");
        let c = app.world().resource::<VrSession>().controllers.unwrap();
        assert!((c.value(ocw_xr::controllers::Input::RightTrigger) - 0.8).abs() < 1e-6);
        let s = run(&mut app, "vr aim 2 0");
        assert!(s.contains("0 to 1"), "{s}");
        run(&mut app, "vr aim off");
        assert_eq!(
            app.world()
                .resource::<ocw_render::vr::pointer::VrPointer>()
                .sim_uv,
            None
        );
        assert!(run(&mut app, "vr status").contains("laser pointer:"));
    }

    /// A warning and a `prof` line the app logs are on the headset's
    /// panel once the right stick's click has been held: through the log
    /// layer, the app's VR set-up and the controller.
    #[test]
    fn holding_the_right_stick_shows_the_apps_log_in_the_headset() {
        use bevy::log::tracing;
        use bevy::log::tracing_subscriber::{Registry, layer::SubscriberExt};
        use ocw_xr::controllers::{ControllerState, Input, InputValue};

        let log = Registry::default().with(ocw_ui::log_ring::RingLayer::default());
        tracing::subscriber::with_default(log, || {
            warn!("a made-up warning");
            info!("prof test: 72.0 fps");
        });
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            bevy::asset::AssetPlugin::default(),
            ConsoleCorePlugin,
        ))
        .init_asset::<Image>()
        .init_asset::<Mesh>()
        .init_asset::<StandardMaterial>()
        .init_resource::<VrSession>()
        .insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
            std::time::Duration::from_millis(100),
        ));
        vr_log(&mut app);
        let mut pads = ControllerState::at_rest(true);
        pads.set(Input::RightStickClick, InputValue::Button(true));
        let mut session = app.world_mut().resource_mut::<VrSession>();
        session.shown = true;
        session.controllers = Some(pads);
        for _ in 0..12 {
            app.update();
        }
        let shown = app.world().resource::<ocw_ui::vr_log::VrLog>();
        assert!(shown.shown);
        let rows: Vec<&str> = shown.rows.iter().map(|r| r.text.as_str()).collect();
        let all = rows.join("\n");
        assert!(all.contains(" W ocw_desktop::vr"), "{all}");
        assert!(all.contains("a made-up warning"), "{all}");
        assert!(all.contains("prof test: 72.0 fps"), "{all}");
        assert!(shown.warnings >= 1);
    }

    /// `vr computer size | tilt` (the settings) set the bike computer, in
    /// their ranges.
    #[test]
    fn the_bike_computer_is_sized_and_tilted() {
        let mut app = app(Start::Off);
        let s = run(&mut app, "vr computer");
        assert!(s.contains("size 275 %, tilt +0°"), "{s}");
        let s = run(&mut app, "vr computer size 350");
        assert!(s.contains("size 350 %"), "{s}");
        let s = run(&mut app, "vr computer tilt -10");
        assert!(s.contains("size 350 %, tilt -10°"), "{s}");
        let s = run(&mut app, "vr computer size 900");
        assert!(s.contains("size 400 %"), "{s}");
        let c = app
            .world()
            .resource::<ocw_render::vr::computer::ComputerSettings>();
        assert_eq!(c.setup.size, 4.0);
        assert_eq!(c.setup.tilt_deg, -10.0);
        let s = run(&mut app, "vr computer size big");
        assert!(!s.contains("size 400"), "{s}");
    }
}
