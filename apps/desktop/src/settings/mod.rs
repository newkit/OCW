//! Settings and rider profiles of the desktop app (spec §3.2.1, M2).
//!
//! - [`registry`]: typed settings in `ocw.toml [settings]` (Bevy-free),
//! - [`riders`]: the local riders in `ocw.toml [riders]` (Bevy-free),
//! - [`pages`]: the Settings / Workshop menu pages as rows of command lines
//!   (Bevy-free; the menu shell renders them),
//! - this module: loading at the start (before the other plugins read
//!   [`Args`]), the console commands `riders.*`; `set` and `get` and the
//!   settings resource are shared with the browser app (`ocw_ui::settings`,
//!   spec §14 Phase 10, B6).
//!
//! Both are sections of the local config file (spec 3.2.4, `crate::config`):
//! `ocw.toml` in the user config directory (`~/.config/ocw/` on Linux,
//! `OCW_CONFIG_DIR` overrides it), or the file `--settings-file` names.
//! The old `settings.toml` and `riders.toml` are migrated into it once.

pub mod pages;
pub mod registry;
pub mod riders;

use bevy::prelude::*;
use clap::ArgMatches;
use clap::parser::ValueSource;
use ocw_render::console::ConsoleState;

use crate::Args;
use crate::config::{ConfigFiles, SettingsStore, Slot};
use registry::{Apply, SETTINGS, Settings, Value};
use riders::Riders;

/// The settings and where they are saved (shared with the browser app).
pub use ocw_ui::settings::UserSettings;

/// The settings saved in `ocw.toml [settings]` (with `[strava]
/// auto_upload`, spec 2.8.1 Q6: [`SettingsStore`]).
pub fn file_settings(settings: Settings, files: ConfigFiles) -> UserSettings {
    UserSettings {
        settings,
        store: Some(Box::new(SettingsStore { files })),
    }
}

/// The rider profiles (shared with the browser app since 4O part 3).
pub use ocw_ui::profiles::{RiderProfiles, local_rider};

impl ocw_ui::profiles::ProfilesStore for Slot {
    fn write(&self, text: &str) -> Result<(), String> {
        Slot::write(self, text)
    }
    fn describe(&self) -> String {
        Slot::describe(self)
    }
}

/// Whether autodrive is on at the start (`controls.autodrive`).
pub fn autodrive_at_start(world: &World) -> bool {
    world
        .get_resource::<UserSettings>()
        .is_none_or(|s| s.value("controls.autodrive").as_bool().expect("a switch"))
}

/// The bots' power range from the settings (`bots.power_*`), read when a
/// session starts; the defaults without settings.
pub fn bot_power_at_start(world: &World) -> ocw_server::botpower::BotPower {
    world
        .get_resource::<UserSettings>()
        .map_or_else(Default::default, |s| s.settings.bot_power())
}

/// What [`load`] found, for the app's resources.
pub struct Loaded {
    pub settings: UserSettings,
    pub riders: RiderProfiles,
    /// Problems to report (also printed to the console at the start).
    pub warnings: Vec<String>,
    /// Where the local config is (`None`: no config directory).
    pub files: Option<ConfigFiles>,
    /// The old files moved into `ocw.toml` / `secrets.toml` at this start
    /// (logged once: they are `*.bak` afterwards).
    pub migrated: Vec<String>,
}

/// What a section parses into, with its warnings.
type Parsed<T> = Result<(T, Vec<String>), String>;

/// The settings section's text: `None` nothing saved yet.
fn read_section<T>(slot: Option<&Slot>, parse: fn(&str) -> Parsed<T>) -> Option<Parsed<T>> {
    let slot = slot?;
    Some(match slot.read() {
        Ok(Some(text)) => parse(&text).map_err(|e| format!("{}: {e}", slot.describe())),
        Ok(None) => parse(""),
        Err(e) => Err(e),
    })
}

/// Loads settings and riders and applies them to the command-line
/// arguments: a setting read at the start (`ride.bots`, …) replaces the
/// option's default unless the option was given (`matches` tells), and a
/// given option becomes the setting's session value. The display name is
/// the riding profile's unless `--name` was given.
pub fn load(args: &mut Args, matches: &ArgMatches) -> Loaded {
    let mut warnings = Vec::new();
    let files = ConfigFiles::from_args(args.settings_file.as_deref());
    let mut migrated = Vec::new();
    if let Some(f) = &files {
        let (notes, problems) = crate::config::migrate(f);
        migrated = notes;
        warnings.extend(problems);
        // Every known key as a commented-out example (spec 3.2.4): new
        // files get them all, older ones the missing ones, once.
        let (notes, problems) = crate::config::fill_examples(f);
        for n in notes {
            tracing::info!("config: {n}");
        }
        // Only logged: a broken file is reported by its sections below.
        for p in problems {
            tracing::warn!("config: {p}");
        }
    }
    // `[settings]`, with `[strava] auto_upload` (spec 2.8.1 Q6) read in.
    let store = files.as_ref().map(|f| SettingsStore { files: f.clone() });
    let parsed = store.as_ref().map(|st| {
        use ocw_ui::settings::TextStore;
        match st.load() {
            Ok(Some(text)) => Settings::parse(&text)
                .map_err(|e| format!("{}: {e}", st.files.section("settings").describe())),
            Ok(None) => Settings::parse(""),
            Err(e) => Err(e),
        }
    });
    let settings = match parsed {
        Some(Ok((s, w))) => {
            warnings.extend(w);
            file_settings(s, store.expect("a store").files)
        }
        Some(Err(e)) => {
            // Keep the broken file: use the defaults and do not save.
            warnings.push(format!("{e}; using the default settings, not saving them"));
            UserSettings::default()
        }
        None => UserSettings::default(),
    };
    let rpath = files.as_ref().map(|f| f.section("riders"));
    let riders = match read_section(rpath.as_ref(), Riders::parse) {
        Some(Ok((r, w))) => {
            warnings.extend(w);
            r
        }
        Some(Err(e)) => {
            warnings.push(format!("{e}; riding as the default rider"));
            Riders::default()
        }
        None => Riders::default(),
    };
    let mut riding = riders.active();
    if let Some(name) = &args.rider {
        match riders.find(name) {
            Some(i) => riding = riders.riders[i].clone(),
            None => warnings.push(format!(
                "--rider {name}: no such profile, riding as {}",
                riding.name
            )),
        }
    }
    let mut out = Loaded {
        settings,
        riders: RiderProfiles {
            riders,
            path: rpath.map(|p| std::sync::Arc::new(p) as _),
            riding,
        },
        warnings,
        files,
        migrated,
    };
    apply_to_args(args, matches, &mut out.settings.settings);
    if !from_command_line(matches, "name") {
        args.name.clone_from(&out.riders.riding.name);
    }
    out
}

fn from_command_line(matches: &ArgMatches, id: &str) -> bool {
    matches.value_source(id) == Some(ValueSource::CommandLine)
}

/// Settings ↔ command-line options (see [`load`]).
pub fn apply_to_args(args: &mut Args, matches: &ArgMatches, settings: &mut Settings) {
    for d in SETTINGS {
        let Apply::Arg(id) = d.apply else { continue };
        if from_command_line(matches, id) {
            let v = match id {
                "power" => Value::Int(args.power.round() as i64),
                "bots" => Value::Int(i64::from(args.bots)),
                "fullscreen" => Value::Bool(args.fullscreen),
                "random_start" => Value::Bool(args.random_start.unwrap_or(true)),
                "vr" => Value::Bool(args.vr),
                "vr_runtime" => Value::Text(args.vr_runtime.clone()),
                _ => unreachable!("unmapped option {id}"),
            };
            settings.set_command_line(d.key, v);
            continue;
        }
        // Only values from the file: the defaults are the options' own
        // (screenshot runs keep their reproducible defaults).
        let Some(v) = settings.file_value(d.key) else {
            continue;
        };
        match (id, v) {
            ("power", Value::Int(w)) => args.power = w as f64,
            ("bots", Value::Int(n)) => args.bots = n as u32,
            ("fullscreen", Value::Bool(b)) => args.fullscreen = b,
            ("random_start", Value::Bool(b)) => args.random_start = Some(b),
            ("vr", Value::Bool(b)) => args.vr = b,
            ("vr_runtime", Value::Text(t)) => args.vr_runtime = t,
            (id, v) => unreachable!("option {id} with value {v:?}"),
        }
    }
}

/// Problems found while loading, printed to the console at the start.
#[derive(Resource, Default)]
pub struct LoadWarnings(pub Vec<String>);

/// The old files moved into `ocw.toml` at this start (spec 3.2.4), logged
/// once.
#[derive(Resource, Default)]
pub struct Migrated(pub Vec<String>);

/// Registers the commands; the app inserts [`UserSettings`] and
/// [`RiderProfiles`] from [`load`] (defaults that are not saved otherwise).
pub struct SettingsPlugin;

impl Plugin for SettingsPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(ocw_ui::settings::SettingsPlugin)
            .init_resource::<RiderProfiles>()
            .init_resource::<LoadWarnings>()
            .init_resource::<Migrated>()
            .add_systems(Startup, print_warnings)
            // `riders.*` (shared with the browser's workshop app, 4Q).
            .add_plugins(ocw_ui::rider_commands::RiderCommandsPlugin);
    }
}

fn print_warnings(
    warnings: Res<LoadWarnings>,
    migrated: Res<Migrated>,
    mut console: ResMut<ConsoleState>,
) {
    for m in &migrated.0 {
        info!("config: moved {m}");
        console.print(format!("config: moved {m}"));
    }
    for w in &warnings.0 {
        warn!("{w}");
        console.print(format!("settings: {w}"));
    }
}

#[cfg(test)]
mod tests {
    use super::riders::Rider;
    use clap::{Arg, Command, CommandFactory, FromArgMatches, value_parser};
    use ocw_render::console::ConsoleCorePlugin;
    use ocw_render::console::{ConsoleAppExt, ConsoleCommand, Permission};

    use super::*;
    use std::path::{Path, PathBuf};

    mod every_setting;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ocw-settings-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Parses the command line as `main` does and loads the settings.
    fn startup(argv: &[&str]) -> (Args, Loaded) {
        let matches = Args::command()
            .try_get_matches_from(argv)
            .expect("valid arguments");
        let mut args = Args::from_arg_matches(&matches).unwrap();
        let loaded = load(&mut args, &matches);
        (args, loaded)
    }

    #[test]
    fn settings_fill_in_options_the_command_line_did_not_give() {
        let dir = temp_dir("args");
        let file = dir.join("settings.toml");
        std::fs::write(
            &file,
            "[ride]\nbots = 2\nrecord = false\n[trainer]\nvirtual_power = 150\n[display]\nfullscreen = true\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("riders.toml"),
            "active = \"Anna\"\n[[rider]]\nname = \"Alex\"\nweight_kg = 80.0\n[[rider]]\nname = \"Anna\"\nweight_kg = 60.0\n",
        )
        .unwrap();
        let f = file.to_str().unwrap();
        let (args, loaded) = startup(&["ocw-desktop", "--settings-file", f]);
        // The old files became sections of the given file (spec 3.2.4).
        assert_eq!(loaded.migrated.len(), 2, "{:?}", loaded.migrated);
        assert!(dir.join("settings.toml.bak").exists() && dir.join("riders.toml.bak").exists());
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(
            text.contains("[settings.ride]") && text.contains("[[riders.rider]]"),
            "{text}"
        );
        // `record = false` is the retired switch (spec 3.2.4a: every ride
        // records): read without a warning, no option set.
        assert_eq!((args.bots, args.power, args.record), (2, 150.0, None));
        assert!(args.fullscreen);
        // Not in the file: the option's own default.
        assert_eq!(args.random_start, None);
        // The display name and weight are the active profile's.
        assert_eq!(args.name, "Anna");
        assert_eq!(loaded.riders.riding.physics().rider_mass_kg, 60.0);
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        // The command line wins for the session and shows as such.
        let (args, loaded) = startup(&[
            "ocw-desktop",
            "--settings-file",
            f,
            "--bots",
            "7",
            "--name",
            "Guest",
            "--rider",
            "alex",
        ]);
        assert_eq!(args.bots, 7);
        assert_eq!(args.name, "Guest");
        assert_eq!(loaded.riders.riding.name, "Alex");
        let s = &loaded.settings.settings;
        assert_eq!(s.line("ride.bots").unwrap(), "ride.bots = 7 (command line)");
        // ... and is not saved.
        assert!(s.to_toml().contains("bots = 2"));
        let (_, loaded) = startup(&["ocw-desktop", "--settings-file", f, "--rider", "Ghost"]);
        assert_eq!(loaded.riders.riding.name, "Anna");
        assert_eq!(loaded.warnings.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_files_mean_defaults_and_a_broken_file_is_kept() {
        let dir = temp_dir("defaults");
        let file = dir.join("settings.toml");
        let f = file.to_str().unwrap();
        let (args, loaded) = startup(&["ocw-desktop", "--settings-file", f]);
        assert_eq!(
            (args.bots, args.power, args.name.as_str()),
            (10, 200.0, "Rider")
        );
        assert_eq!(loaded.riders.riding, Rider::default());
        // The place as shown: `~/…` when the temp folder is in the home
        // folder (Windows: AppData\Local\Temp).
        let at = loaded.settings.location().expect("a store");
        assert!(at.starts_with("file: "), "{at}");
        assert!(at.ends_with("settings.toml [settings]"), "{at}");
        // The registry defaults are the options' defaults.
        for (key, value) in [
            ("ride.bots", args.bots.to_string()),
            ("trainer.virtual_power", format!("{}", args.power)),
        ] {
            assert_eq!(loaded.settings.value(key).to_string(), value, "{key}");
        }
        std::fs::write(&file, "[display\n").unwrap();
        let (_, loaded) = startup(&["ocw-desktop", "--settings-file", f]);
        // The settings and the local riders are both in the broken file.
        assert_eq!(loaded.warnings.len(), 2, "{:?}", loaded.warnings);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "[display\n");
        assert_eq!(loaded.settings.location(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn app(dir: &Path) -> App {
        let files = ConfigFiles::in_dir(dir);
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            ConsoleCorePlugin,
            SettingsPlugin,
            crate::audio::GameAudioPlugin {
                backend: crate::audio::Backend::Null,
            },
            // `sky.night` / `sky.mode` / `sky.lights` (Display settings).
            ocw_render::sky::SkyPlugin,
            // `ortho` (display.orthophoto).
            ocw_render::ortho::OrthoPlugin,
            // `road_barriers` (display.road_barriers).
            ocw_render::obstacles::ObstaclesPlugin,
            // `ground_detail` (display.ground_detail).
            ocw_render::ground_detail::GroundDetailCommandPlugin,
            // `quality` (display.quality), `look.vivid`
            // (display.vivid_color_mode).
            (
                ocw_ui::quality::QualityPlugin,
                ocw_render::colour::ColourPlugin,
            ),
            // `files.home` (the OCW folder, spec 3.2.4a).
            crate::home::HomePlugin {
                home: Some(crate::home::Home::under(&dir.join("home"))),
            },
            crate::activities::ActivitiesPlugin,
        ))
        .insert_resource(file_settings(Settings::default(), files.clone()))
        .insert_resource(RiderProfiles {
            riders: Riders::default(),
            path: Some(std::sync::Arc::new(files.section("riders"))),
            riding: Rider::default(),
        })
        // Registered by the devices plugin in the app.
        .console_command(ConsoleCommand::new(
            Permission::User,
            Command::new("trainer.difficulty").arg(
                Arg::new("percent")
                    .required(true)
                    .value_parser(value_parser!(f64)),
            ),
            |_, _| Ok(String::new()),
        ));
        // `vr mirror` (vr.mirror), registered by `vr::add` in the app.
        crate::vr::register_console(&mut app);
        app
    }

    /// `ocw.toml [settings]` as saved.
    fn saved_settings(dir: &Path) -> String {
        ConfigFiles::in_dir(dir)
            .section("settings")
            .read()
            .unwrap()
            .unwrap_or_default()
    }

    /// The local riders of `ocw.toml [riders]` as saved.
    fn saved_riders(dir: &Path) -> (Riders, Vec<String>) {
        let text = ConfigFiles::in_dir(dir)
            .section("riders")
            .read()
            .unwrap()
            .unwrap();
        Riders::parse(&text).unwrap()
    }

    fn run(app: &mut App, line: &str) -> Vec<String> {
        app.world_mut().resource_mut::<ConsoleState>().queue(line);
        app.update();
        let log = app.world().resource::<ConsoleState>().log().to_vec();
        let at = log.iter().rposition(|l| l == &format!("> {line}")).unwrap();
        log[at + 1..].to_vec()
    }

    #[test]
    fn set_and_get_commands() {
        let dir = temp_dir("commands");
        let mut app = app(&dir);
        assert_eq!(run(&mut app, "set display.fps on")[0], "display.fps = on");
        // A live setting is applied at once with its command.
        assert!(app.world().resource::<ocw_render::hud::ShowFps>().0);
        // The orthophoto corridor (spec §14 Phase 8 T7): on by default.
        assert!(
            app.world()
                .resource::<ocw_render::ortho::OrthoSettings>()
                .enabled
        );
        assert_eq!(
            run(&mut app, "set display.orthophoto off")[0],
            "display.orthophoto = off"
        );
        assert!(
            !app.world()
                .resource::<ocw_render::ortho::OrthoSettings>()
                .enabled
        );
        // Road barriers (spec §14 Phase 12 Q7): hidden by default.
        assert!(
            !app.world()
                .resource::<ocw_render::obstacles::ObstacleSettings>()
                .road_barriers
        );
        assert_eq!(
            run(&mut app, "set display.road_barriers on")[0],
            "display.road_barriers = on"
        );
        assert!(
            app.world()
                .resource::<ocw_render::obstacles::ObstacleSettings>()
                .road_barriers
        );
        // The ground detail (spec 4.6.2 Q1): auto by default, low and full
        // override the preset.
        let gd = |app: &App| {
            app.world()
                .resource::<ocw_render::ground_detail::GroundDetailSettings>()
                .mode
        };
        use ocw_render::ground_detail::GroundDetailMode;
        assert_eq!(gd(&app), GroundDetailMode::Auto);
        assert_eq!(
            run(&mut app, "set display.ground_detail low")[0],
            "display.ground_detail = low"
        );
        assert_eq!(gd(&app), GroundDetailMode::Low);
        run(&mut app, "set display.ground_detail auto");
        assert_eq!(gd(&app), GroundDetailMode::Auto);
        let saved = saved_settings(dir.as_path());
        assert!(saved.contains("[display]\nfps = true"), "{saved}");
        assert_eq!(
            run(&mut app, "set ride.bots 2")[0],
            "ride.bots = 2, from the next start (R restarts)"
        );
        assert!(
            run(&mut app, "set ride.bots 99")[0]
                .starts_with("error: ride.bots: 99 is out of range")
        );
        assert!(run(&mut app, "set nope 1")[0].starts_with("error: unknown setting"));
        assert_eq!(
            run(&mut app, "set --temp display.camera top")[0],
            "display.camera = top (this session)"
        );
        assert_eq!(
            *app.world().resource::<ocw_render::camera::CameraMode>(),
            ocw_render::camera::CameraMode::Top
        );
        let saved = saved_settings(dir.as_path());
        assert!(!saved.contains("camera"), "{saved}");
        let get = run(&mut app, "get display.camera");
        assert_eq!(get[0], "display.camera = top (temporary)");
        assert!(get[1].contains("chase, side, top"));
        let all = run(&mut app, "get");
        assert_eq!(all.len(), SETTINGS.len() + 1);
        assert!(all.iter().any(|l| l == "ride.bots = 2 (saved)"));
        assert!(all.last().unwrap().starts_with("file: "));
        // `set` is a user command: it works without dev permission.
        assert_eq!(
            app.world().resource::<ConsoleState>().permission,
            Permission::User
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Regression (spec 14 Phase 9, 9B; realism plan L1b): the desktop's sky
    /// was pale because the flat sky colour behind Bevy's atmosphere shone
    /// through. As the rider switches it: whatever `display.sky`, the quality
    /// and the world are changed to, behind the atmosphere it is black by
    /// day.
    #[test]
    fn nothing_is_behind_the_atmosphere_in_any_setting() {
        let dir = temp_dir("sky-backing");
        let mut app = app(&dir);
        let noon = || {
            let zone = ocw_sky::Zone::get("Europe/Vaduz").unwrap();
            let (ms, _) = zone.instant((2026, 6, 21), (13, 23, 0)).unwrap();
            let sky = ocw_sky::Sky::at(ms, &zone, ocw_sky::zone::DEFAULT_PLACE, 0.1);
            let mut view = ocw_render::RideView::new(ocw_world::Route::test_loop());
            view.sky = Some(ocw_render::sky::SkyView {
                hud: sky.hud_clock(),
                sky,
            });
            view
        };
        app.insert_resource(ClearColor::default())
            .insert_resource(noon());
        app.update();
        let clear = |app: &mut App| {
            app.update();
            app.world().resource::<ClearColor>().0.to_linear()
        };
        let black = |c: LinearRgba| c.red + c.green + c.blue == 0.0;
        assert!(black(clear(&mut app)), "at the start");
        for quality in ["low", "medium", "high", "auto"] {
            run(&mut app, &format!("set display.quality {quality}"));
            assert!(black(clear(&mut app)), "{quality}");
            assert_eq!(
                run(&mut app, "set display.sky simple")[0],
                "display.sky = simple"
            );
            assert!(!black(clear(&mut app)), "{quality}: no atmosphere");
            run(&mut app, "set display.sky atmosphere");
            assert!(black(clear(&mut app)), "{quality}: and back");
            app.insert_resource(noon());
            assert!(black(clear(&mut app)), "{quality}: another world");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rider_commands_manage_the_profiles() {
        let dir = temp_dir("riders");
        let mut app = app(&dir);
        assert!(run(&mut app, "riders.list")[0].starts_with("no profiles"));
        assert_eq!(
            run(&mut app, "riders.add Alex --weight 78 --ftp 250")[0],
            "added Alex: 78 kg, FTP 250 W (applies from the next start; R restarts)"
        );
        run(&mut app, "riders.add \"Anna B\" --weight 61.5 --height 168");
        assert!(run(&mut app, "riders.add Heavy --weight 260")[0].starts_with("error: weight"));
        assert_eq!(
            run(&mut app, "riders.select \"anna b\"")[0],
            "riding as Anna B (61.5 kg, 168 cm) (applies from the next start; R restarts)"
        );
        assert_eq!(
            run(&mut app, "riders.edit Alex --weight 77 --no-ftp")[0],
            "Alex: 77 kg (applies from the next start; R restarts)"
        );
        let list = run(&mut app, "riders.list");
        assert_eq!(list[0], "  Alex: 77 kg");
        assert_eq!(list[1], "* Anna B: 61.5 kg, 168 cm");
        assert_eq!(list[2], "riding now: Rider (75 kg)");
        // Saved: the next start rides Anna B with 61.5 kg.
        let (r, _) = saved_riders(&dir);
        assert_eq!(r.active().physics().rider_mass_kg, 61.5);
        assert!(run(&mut app, "riders.remove Nobody")[0].starts_with("error: no rider"));
        run(&mut app, "riders.remove \"Anna B\"");
        assert_eq!(
            app.world().resource::<RiderProfiles>().riders.active().name,
            "Alex"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The local rider of *Ride locally* (spec 3.2.4 Q4) is kept in
    /// `ocw.toml [riders]`: name, weight, height, FTP come back at the next
    /// start.
    #[test]
    fn the_local_rider_round_trips_through_ocw_toml() {
        let dir = temp_dir("local-rider");
        let mut app = app(&dir);
        run(
            &mut app,
            "riders.add \"Ada Rider\" --weight 61 --height 168 --ftp 230",
        );
        let text = std::fs::read_to_string(dir.join("ocw.toml")).unwrap();
        assert!(text.lines().any(|l| l == "[[riders.rider]]"), "{text}");
        let f = dir.join("ocw.toml");
        let (args, loaded) = startup(&["ocw-desktop", "--settings-file", f.to_str().unwrap()]);
        assert!(loaded.migrated.is_empty());
        let r = &loaded.riders.riding;
        assert_eq!(
            (r.name.as_str(), r.weight_kg, r.height_cm, r.ftp_w),
            ("Ada Rider", 61.0, Some(168.0), Some(230))
        );
        assert_eq!(args.name, "Ada Rider");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Bike and look from the console (spec §2.5): validated, saved in
    /// riders.toml, the bike picks the physics profile.
    #[test]
    fn riders_bike_options() {
        let dir = temp_dir("bike");
        let mut app = app(&dir);
        assert_eq!(
            run(&mut app, "riders.add Alex --weight 78 --bike tt")[0],
            "added Alex: 78 kg (applies from the next start; R restarts)"
        );
        assert_eq!(
            run(
                &mut app,
                "riders.edit Alex --bike gravel --frame-color #1E88E5 --kit sash"
            )[0],
            "Alex: 78 kg; Gravel, frame #1E88E5, jersey #FF1472 (sash) (applies from the next start; R restarts)"
        );
        for bad in [
            "riders.edit Alex --bike rocket",
            "riders.edit Alex --frame-color blue",
            "riders.edit Alex --kit stars",
        ] {
            assert!(run(&mut app, bad)[0].starts_with("error"), "{bad}");
        }
        let (r, _) = saved_riders(&dir);
        let alex = r.active();
        assert_eq!(
            alex.physics(),
            ocw_core::RiderProfile::curated(ocw_core::ProfileId::Gravel, 78.0)
        );
        assert_eq!(alex.look().frame, ocw_core::Rgb(0x1E88E5));
        assert_eq!(alex.look().pattern, ocw_core::KitPattern::Sash);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Every row of every page runs a command line the console accepts
    /// (registered command, valid arguments) – except the ones that need
    /// the rest of the app (devices, Strava, the HUD), checked by name.
    #[test]
    fn page_rows_run_valid_commands() {
        let dir = temp_dir("pages");
        let mut app = app(&dir);
        run(&mut app, "riders.add Alex --weight 78");
        use ocw_render::navi_screens::NaviScreen;
        let mut lines = Vec::new();
        for page in pages::Page::TABS.into_iter().chain([
            pages::Page::Rider(0),
            pages::Page::OwnRider,
            pages::Page::RidingAids,
            pages::Page::Folders,
            pages::Page::Hud,
            pages::Page::Graphics,
            pages::Page::ViewDistance,
            pages::Page::WorldDetail,
            pages::Page::Photographer,
            pages::Page::Vr,
            pages::Page::NaviScreens,
            pages::Page::NaviList,
            pages::Page::NaviScreen(NaviScreen::Ride),
            pages::Page::NaviFields(NaviScreen::Ride),
            pages::Page::NaviPickGroup(NaviScreen::Ride, 0, 1),
            pages::Page::NaviReset,
            pages::Page::EventRules,
            pages::Page::EventIncidents,
        ]) {
            let rows = {
                let w = app.world();
                pages::rows(
                    page,
                    &w.resource::<UserSettings>().settings,
                    &w.resource::<RiderProfiles>().riders,
                )
            };
            for r in rows {
                lines.extend(r.left.into_iter().chain(r.right));
                if let Some(pages::Activate::Command(c)) = r.confirm {
                    lines.push(c);
                }
            }
        }
        let elsewhere = ["devices.", "strava.", "hud", "god.", "photographer"];
        // The name's dice renames the rider (spec §14 Phase 4, 4N N1): run
        // last, the other lines name the rider.
        let (renames, lines): (Vec<String>, Vec<String>) =
            lines.into_iter().partition(|l| l.contains("--rename"));
        assert!(!renames.is_empty(), "the Name row rolls the dice");
        for line in lines.into_iter().chain(renames) {
            // God mode's settings apply through its own plugin (`god.invert`).
            if elsewhere.iter().any(|p| line.starts_with(p))
                || line.contains("riders.remove")
                || line.contains("controls.invert_y")
                || line.contains("controls.god_flight")
                // Collisions apply through the connection's commands.
                || line.contains("ride.collisions")
                || line.contains("ride.chaotic_bots")
                || line.contains("ride.damage")
                || line.contains("ride.proximity_cue")
                || line.contains("ride.hit_warning")
                || line.contains("ride.roundabout_exit")
                || line.contains("display.camera_shake")
                // The ride photographer's plugin is not in this test app.
                || line.contains("photographer.enabled")
                || line.contains("photographer.others")
                // The Strava plugin (`strava.auto_upload`) is not either.
                || line.contains("strava.auto_upload")
            {
                continue;
            }
            let out = run(&mut app, &line);
            assert!(
                out.iter().all(|l| !l.starts_with("error")),
                "{line}: {out:?}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
