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
use clap::parser::ValueSource;
use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, ConsoleState, Permission};

use crate::Args;
use crate::config::{ConfigFiles, SettingsStore, Slot};
use registry::{Apply, SETTINGS, Settings, Value};
use riders::{Rider, RiderEdit, Riders};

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

/// The desktop's notes on the profiles.
trait NextStart {
    fn next_start_note(&self) -> &'static str;
}

impl NextStart for RiderProfiles {
    /// A note when the next start would ride another profile than now.
    fn next_start_note(&self) -> &'static str {
        if self.riders.active() == self.riding {
            ""
        } else {
            " (applies from the next start; R restarts)"
        }
    }
}

/// Whether autodrive is on at the start (`controls.autodrive`).
pub fn autodrive_at_start(world: &World) -> bool {
    world
        .get_resource::<UserSettings>()
        .is_none_or(|s| s.value("controls.autodrive").as_bool().expect("a switch"))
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
                "record" => Value::Bool(args.record.unwrap_or(true)),
                "vr" => Value::Bool(args.vr),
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
            ("record", Value::Bool(b)) => args.record = Some(b),
            ("vr", Value::Bool(b)) => args.vr = b,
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
            .add_systems(Startup, print_warnings);
        register_commands(app);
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

fn rider_args(c: Command) -> Command {
    c.arg(
        Arg::new("weight")
            .long("weight")
            .value_name("KG")
            .value_parser(value_parser!(f64))
            .help("Body weight in kg (30 to 200)"),
    )
    .arg(
        Arg::new("height")
            .long("height")
            .value_name("CM")
            .value_parser(value_parser!(f64))
            .help("Body height in cm"),
    )
    .arg(
        Arg::new("ftp")
            .long("ftp")
            .value_name("W")
            .value_parser(value_parser!(f64))
            .help("Functional threshold power in W"),
    )
    .arg(
        Arg::new("bike")
            .long("bike")
            .value_name("PROFILE")
            .value_parser(parse_bike)
            .help(bike_help()),
    )
    .arg(colour_arg(
        "frame_color",
        "frame-color",
        "Frame colour, #RRGGBB",
    ))
    .arg(colour_arg(
        "jersey_color",
        "jersey-color",
        "Jersey colour, #RRGGBB",
    ))
    .arg(colour_arg(
        "helmet_color",
        "helmet-color",
        "Helmet colour, #RRGGBB",
    ))
    .arg(
        Arg::new("kit")
            .long("kit")
            .value_name("PATTERN")
            .value_parser(|s: &str| {
                ocw_core::KitPattern::parse(s).ok_or_else(|| {
                    "plain, band, sash, stripes, chevrons, gradient or newkit".to_string()
                })
            })
            .help("Jersey pattern: plain, band, sash, stripes, chevrons, gradient, newkit"),
    )
}

fn bike_help() -> String {
    let ids: Vec<&str> = ocw_core::ProfileId::ALL.iter().map(|p| p.id()).collect();
    format!("Bike (physics profile): {}", ids.join(", "))
}

fn parse_bike(s: &str) -> Result<ocw_core::ProfileId, String> {
    ocw_core::ProfileId::parse(s).ok_or_else(|| format!("unknown bike {s:?}; {}", bike_help()))
}

fn colour_arg(id: &'static str, long: &'static str, help: &'static str) -> Arg {
    Arg::new(id)
        .long(long)
        .value_name("#RRGGBB")
        .value_parser(|s: &str| {
            ocw_core::Rgb::parse(s).ok_or_else(|| format!("{s:?} is not a colour #RRGGBB"))
        })
        .help(help)
}

fn ftp(m: &ArgMatches) -> Option<u32> {
    m.get_one::<f64>("ftp").map(|f| f.round().max(0.0) as u32)
}

/// The bike and look options of `riders.add` / `riders.edit`.
fn bike_edit(m: &ArgMatches, mut edit: RiderEdit) -> RiderEdit {
    edit.bike = m.get_one::<ocw_core::ProfileId>("bike").copied();
    edit.frame = m.get_one::<ocw_core::Rgb>("frame_color").copied();
    edit.jersey = m.get_one::<ocw_core::Rgb>("jersey_color").copied();
    edit.helmet = m.get_one::<ocw_core::Rgb>("helmet_color").copied();
    edit.pattern = m.get_one::<ocw_core::KitPattern>("kit").copied();
    edit
}

fn register_commands(app: &mut App) {
    app.console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("riders.list")
            .about("Show the rider profiles (* = chosen for the next start)"),
        |world, _| {
            let p = world.resource::<RiderProfiles>();
            let mut out = Vec::new();
            for r in &p.riders.riders {
                let mark = if p.riders.is_active(&r.name) {
                    '*'
                } else {
                    ' '
                };
                out.push(format!("{mark} {}: {}", r.name, r.summary()));
            }
            if out.is_empty() {
                out.push("no profiles (riders.add NAME --weight KG adds one)".into());
            }
            out.push(format!(
                "riding now: {} ({})",
                p.riding.name,
                p.riding.summary()
            ));
            if let Some(path) = &p.path {
                out.push(format!("file: {}", path.describe()));
            }
            Ok(out.join("\n"))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        rider_args(
            Command::new("riders.add")
                .about("Add a rider profile (the first one becomes the chosen rider)")
                .arg(Arg::new("name").required(true)),
        ),
        |world, m| {
            let rider = Rider {
                name: m.get_one::<String>("name").expect("required").clone(),
                weight_kg: m.get_one::<f64>("weight").copied().unwrap_or(75.0),
                height_cm: m.get_one::<f64>("height").copied(),
                ftp_w: ftp(m),
                ..Rider::default()
            };
            let mut p = world.resource_mut::<RiderProfiles>();
            p.riders.add(rider)?;
            // The name as stored (normalized, spec §14 Phase 4, 4N N1).
            let rider = p.riders.riders.last().cloned().expect("just added");
            let bike = bike_edit(m, RiderEdit::default());
            let rider = if bike == RiderEdit::default() {
                rider
            } else {
                p.riders.edit(&rider.name, bike)?
            };
            p.save()?;
            Ok(format!(
                "added {}: {}{}",
                rider.name,
                rider.summary(),
                p.next_start_note()
            ))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        rider_args(
            Command::new("riders.edit")
                .about("Change a rider profile")
                .arg(Arg::new("name").required(true))
                .arg(
                    Arg::new("rename")
                        .long("rename")
                        .value_name("NEW")
                        .help("New name"),
                )
                .arg(
                    Arg::new("no_height")
                        .long("no-height")
                        .action(ArgAction::SetTrue)
                        .conflicts_with("height"),
                )
                .arg(
                    Arg::new("no_ftp")
                        .long("no-ftp")
                        .action(ArgAction::SetTrue)
                        .conflicts_with("ftp"),
                ),
        ),
        |world, m| {
            let name = m.get_one::<String>("name").expect("required").clone();
            let edit = RiderEdit {
                name: m.get_one::<String>("rename").cloned(),
                weight_kg: m.get_one::<f64>("weight").copied(),
                height_cm: if m.get_flag("no_height") {
                    Some(None)
                } else {
                    m.get_one::<f64>("height").map(|h| Some(*h))
                },
                ftp_w: if m.get_flag("no_ftp") {
                    Some(None)
                } else {
                    ftp(m).map(Some)
                },
                ..RiderEdit::default()
            };
            let edit = bike_edit(m, edit);
            // The name is frozen while the rider is an entrant of a
            // running event; otherwise a new name applies from the next
            // ride (spec §14 Phase 4, 4N Q15).
            if edit.name.is_some() {
                let riding = &world.resource::<RiderProfiles>().riding.name;
                let in_event = riding.eq_ignore_ascii_case(&name)
                    && world
                        .get_resource::<crate::connection::ClientState>()
                        .is_some_and(|c| c.0.in_running_event());
                ocw_core::name::rename_allowed(false, in_event)?;
            }
            let bike_changed = edit.bike.is_some()
                || edit.frame.is_some()
                || edit.jersey.is_some()
                || edit.helmet.is_some()
                || edit.pattern.is_some();
            let mut p = world.resource_mut::<RiderProfiles>();
            let r = p.riders.edit(&name, edit)?;
            p.save()?;
            let bike = if bike_changed {
                format!("; {}", r.bike_summary())
            } else {
                String::new()
            };
            Ok(format!(
                "{}: {}{bike}{}",
                r.name,
                r.summary(),
                p.next_start_note()
            ))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("riders.remove")
            .about("Delete a rider profile")
            .arg(Arg::new("name").required(true)),
        |world, m| {
            let name = m.get_one::<String>("name").expect("required");
            let mut p = world.resource_mut::<RiderProfiles>();
            let r = p.riders.remove(name)?;
            p.save()?;
            Ok(format!("deleted {}{}", r.name, p.next_start_note()))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("riders.select")
            .about("Choose who rides (weight for the physics and the trainer, from the next start)")
            .arg(Arg::new("name").required(true)),
        |world, m| {
            let name = m.get_one::<String>("name").expect("required");
            let mut p = world.resource_mut::<RiderProfiles>();
            let r = p.riders.select(name)?;
            p.save()?;
            Ok(format!(
                "riding as {} ({}){}",
                r.name,
                r.summary(),
                p.next_start_note()
            ))
        },
    ));
}

#[cfg(test)]
mod tests {
    use clap::{CommandFactory, FromArgMatches};
    use ocw_render::console::ConsoleCorePlugin;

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
        assert_eq!(
            (args.bots, args.power, args.record),
            (2, 150.0, Some(false))
        );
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
            // `quality` (display.quality).
            ocw_ui::quality::QualityPlugin,
            // `activities.folder` (the Strava recordings' folder).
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
        let mut lines = Vec::new();
        for page in pages::Page::TABS.into_iter().chain([
            pages::Page::Rider(0),
            pages::Page::Bike(0),
            pages::Page::RidingAids,
            pages::Page::Folders,
            pages::Page::Hud,
            pages::Page::Graphics,
            pages::Page::ViewDistance,
            pages::Page::WorldDetail,
            pages::Page::Photographer,
            pages::Page::Vr,
            pages::Page::EventRules,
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
