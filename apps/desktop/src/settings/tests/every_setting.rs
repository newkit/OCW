//! Every setting survives a restart and reaches its consumer (spec 11.4.3
//! T8): for each of the registry's settings, a value other than its
//! default is set with the console's `set` (as the menu and the console
//! do), the app ends, a new start reads `ocw.toml` the way `main` does,
//! and the value is back (saved, not the default) and gets to whatever
//! uses it – the console command it applies through (registered, the
//! value accepted by its definition, and for the HUD's switches the
//! resource it changes), the command-line option it fills, the key and
//! button bindings, autodrive at the start. A setting added to the
//! registry is covered by the loop at once.

use ocw_client::bindings::{ACTIONS, Bindings, Device};
use ocw_client::settings::{Kind, SettingDef, Source};
use ocw_render::console::check_line;

use super::*;

/// A valid value of `d` other than its default.
fn other_value(d: &SettingDef, dir: &Path) -> String {
    let default = d.default_value();
    match d.kind {
        Kind::Text => match d.key {
            ocw_client::public::SETTING | ocw_client::public::ACCOUNT_SETTING => "off".into(),
            "files.home" => dir.join("Ada Rider OCW").to_string_lossy().into_owned(),
            _ => "Ada Headset".into(),
        },
        _ => {
            let up = d.step(&default, 1);
            let v = if up == default {
                d.step(&default, -1)
            } else {
                up
            };
            assert_ne!(v, default, "{}: no other value", d.key);
            v.to_string()
        }
    }
}

/// A console argument: quoted when it has spaces.
fn arg(v: &str) -> String {
    if v.contains(' ') {
        format!("\"{v}\"")
    } else {
        v.to_owned()
    }
}

/// The test app of the settings tests with every plugin that registers a
/// command a setting applies through (built, not run: the lines are
/// checked against the commands' definitions).
fn consumers(dir: &Path) -> App {
    fn add<P: Plugin>(app: &mut App, p: P) {
        if !app.is_plugin_added::<P>() {
            app.add_plugins(p);
        }
    }
    let mut app = app(dir);
    add(&mut app, ocw_ui::god::GodPlugin);
    add(&mut app, ocw_ui::weather::WeatherPlugin);
    add(&mut app, ocw_ui::access::AccessPlugin);
    add(&mut app, ocw_ui::view_distance::ViewDistancePlugin);
    add(&mut app, ocw_ui::perf::PerfPlugin);
    add(
        &mut app,
        ocw_ui::photographer::PhotographerPlugin { scale: 1.0 },
    );
    add(&mut app, crate::voice::VoicePlugin);
    add(&mut app, crate::strava::StravaPlugin::default());
    ocw_ui::collisions::register_commands(&mut app);
    ocw_ui::collisions::register_camera_shake(&mut app);
    ocw_ui::roundabout::register_commands(&mut app);
    ocw_ui::traffic::register_commands(&mut app);
    app
}

#[test]
fn every_setting_survives_a_restart_and_reaches_its_consumer() {
    let dir = temp_dir("every-setting");
    let file = dir.join("ocw.toml");
    let f = file.to_str().unwrap().to_owned();
    // The first start: every setting set to another value.
    let (_, first) = startup(&["ocw-desktop", "--settings-file", &f]);
    let mut app1 = app(&dir);
    app1.insert_resource(first.settings);
    let mut wanted = Vec::new();
    for d in SETTINGS {
        let v = other_value(d, &dir);
        let out = run(&mut app1, &format!("set {} {}", d.key, arg(&v)));
        assert!(
            out.first()
                .is_some_and(|l| l.starts_with(&format!("{} = ", d.key))),
            "set {} {v}: {out:?}",
            d.key
        );
        wanted.push((d, d.parse(&v).expect("a valid value")));
    }
    drop(app1);
    // The next start reads the file as `main` does.
    let (args, loaded) = startup(&["ocw-desktop", "--settings-file", &f]);
    assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
    let s = &loaded.settings.settings;
    for (d, v) in &wanted {
        assert_eq!(
            s.get_with_source(d.key).unwrap(),
            (v.clone(), Source::File),
            "{} after the restart",
            d.key
        );
    }
    // To the consumers: the apply lines run at the start (`main`'s
    // `startup_commands`) are the values', and each is a line the
    // consumer's command accepts.
    let lines = s.startup_commands();
    let consumers = consumers(&dir);
    let bindings = Bindings::from_settings(s);
    for (d, v) in &wanted {
        match d.apply {
            Apply::Command(_) => {
                let line = d.apply_command(v).unwrap();
                assert!(
                    lines.contains(&line),
                    "{}: {line} not run at the start",
                    d.key
                );
                if let Err(e) = check_line(consumers.world(), &line) {
                    panic!("{}: {line}: {e}", d.key);
                }
            }
            Apply::Arg(id) => {
                let got = match id {
                    "power" => Value::Int(args.power.round() as i64),
                    "bots" => Value::Int(i64::from(args.bots)),
                    "fullscreen" => Value::Bool(args.fullscreen),
                    "random_start" => Value::Bool(args.random_start.unwrap_or(true)),
                    "vr" => Value::Bool(args.vr),
                    "vr_runtime" => Value::Text(args.vr_runtime.clone()),
                    other => panic!("{}: the option {other} has no row here", d.key),
                };
                assert_eq!(&got, v, "{}: --{id}", d.key);
            }
            Apply::App => {
                // Key and button bindings: the bindings the input reads.
                if let Some(a) = ACTIONS
                    .iter()
                    .find(|a| a.action.key_setting() == d.key || a.action.pad_setting() == d.key)
                {
                    let device = if d.key.starts_with("keys.") {
                        Device::Key
                    } else {
                        Device::Pad
                    };
                    assert_eq!(
                        bindings.get(a.action, device),
                        v.to_string(),
                        "{}: the binding",
                        d.key
                    );
                }
            }
        }
    }
    // Some consumers' effects, run as at the start in the settings' test
    // app: the HUD's switches and units, autodrive at the start.
    let mut app2 = app(&dir);
    app2.insert_resource(loaded.settings)
        .add_plugins(ocw_ui::perf::PerfPlugin);
    {
        let mut console = app2.world_mut().resource_mut::<ConsoleState>();
        for line in &lines {
            console.queue(line.clone());
        }
    }
    app2.update();
    let w = app2.world();
    let vivid = w.resource::<ocw_render::colour::ColourLook>().strength();
    assert_eq!(vivid, 0.9, "display.vivid_color_mode one step down");
    let on = |key: &str| {
        wanted
            .iter()
            .find(|(d, _)| d.key == key)
            .and_then(|(_, v)| v.as_bool())
            .unwrap()
    };
    assert_eq!(
        w.resource::<ocw_render::hud::ShowFps>().0,
        on("display.fps")
    );
    assert_eq!(
        w.resource::<ocw_render::net_overlay::NetOverlay>().show,
        on("display.net_overlay")
    );
    assert_eq!(
        w.resource::<ocw_render::perf_graph::PerfGraph>().show,
        on("display.perf_graph")
    );
    assert_eq!(
        w.resource::<ocw_render::hud::ShowGps>().0,
        on("display.gps")
    );
    assert_eq!(
        w.resource::<ocw_render::hud::HudDetails>().0,
        on("display.hud_details")
    );
    assert_eq!(
        w.resource::<ocw_render::navi_map::ShowMap>().0,
        on("display.map")
    );
    assert_ne!(
        w.resource::<ocw_render::navi_screens::NaviScreens>().auto,
        ocw_render::navi_screens::AutoSwitch::default(),
        "display.navi_auto"
    );
    let navi = w
        .resource::<ocw_render::navi_screens::NaviScreens>()
        .config();
    for (d, v) in &wanted {
        let Some((_, list)) = d
            .apply_command(v)
            .filter(|_| matches!(d.kind, Kind::NaviScreens | Kind::NaviFields))
            .and_then(|l| {
                l.rsplit_once(' ')
                    .map(|(a, b)| (a.to_owned(), b.to_owned()))
            })
        else {
            continue;
        };
        let screen = d.key.trim_start_matches("display.navi_");
        let now = match ocw_render::navi_screens::NaviScreen::parse(screen) {
            Some(s) => ocw_render::navi_config::fields_text(navi.fields(s)),
            None => ocw_render::navi_config::screens_text(navi.screens()),
        };
        assert_eq!(now, list, "{}", d.key);
    }
    assert_eq!(
        *w.resource::<ocw_render::hud::Units>(),
        ocw_render::hud::Units::Imperial,
        "display.units"
    );
    assert_ne!(
        *w.resource::<ocw_render::camera::CameraMode>(),
        ocw_render::camera::CameraMode::default(),
        "display.camera"
    );
    assert!(
        !crate::settings::autodrive_at_start(w),
        "controls.autodrive"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
