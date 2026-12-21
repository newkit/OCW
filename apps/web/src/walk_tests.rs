//! The menu and console walk in the browser app's glue (spec 11.4.3 T6),
//! natively: the shared menu walked from the top page by the keys only, a
//! gamepad only and touch only (`ocw_ui::menu_walk`) on the browser's
//! platform – every page of the model where
//! [`ocw_ui::menu_walk::expect`] says, every row's line a registered
//! command –; every console command's `--help` and one run without
//! arguments, without a panic. Headless: the session's local server, the
//! virtual trainer, no page.

use bevy::input::touch::TouchInput;
use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use ocw_client::menu::model::Platform;
use ocw_render::RideView;
use ocw_render::console::{ConsoleCorePlugin, ConsoleState, Permission};
use ocw_ui::menu_walk::{self, Via};

use crate::plugin::{Session, WebSessionPlugin};
use crate::session::SessionConfig;

/// The browser app's plugins as `app_with_settings` adds them (no page:
/// no renderer, no Web Audio, no WebTransport), with the account.
fn app() -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, ConsoleCorePlugin))
        .insert_resource(TimeUpdateStrategy::ManualDuration(
            std::time::Duration::from_millis(20),
        ))
        .insert_resource(Time::<Fixed>::from_hz(f64::from(ocw_core::SIM_TICK_HZ)))
        .add_message::<AppExit>()
        .add_message::<TouchInput>()
        .init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<ButtonInput<MouseButton>>()
        .insert_resource(RideView::new(ocw_world::Route::test_hills()))
        .add_plugins(WebSessionPlugin {
            config: SessionConfig::default(),
        })
        .add_plugins((
            crate::settings::WebSettingsPlugin,
            crate::audio::WebAudioPlugin,
            crate::voice::WebVoicePlugin,
        ))
        .add_plugins(crate::ui::WebUiPlugin::default())
        .add_plugins(crate::account::WebAccountPlugin);
    app.world_mut().resource_mut::<ConsoleState>().permission = Permission::Dev;
    for _ in 0..300 {
        app.update();
        if app
            .world()
            .resource::<Session>()
            .0
            .client
            .rider_id()
            .is_some()
        {
            break;
        }
    }
    app
}

/// Rows known to run a command the browser does not have (the walk then
/// prints them instead of failing); empty since v7.89 – the Riders and
/// Strava pages this walk found (2026-11-30: `riders.add`, `strava.*`)
/// are left out of the browser's menu (`Page::on`). An entry is a bug.
const KNOWN_UNREGISTERED: &[(&str, &str)] = &[];

fn walk(via: Via) {
    let mut app = app();
    let w = menu_walk::walk(&mut app, via);
    let names = menu_walk::command_names(&mut app);
    let mut fails = menu_walk::verdict(&w, Platform::Browser, via);
    for line in &w.lines {
        let first = line.split_whitespace().next().unwrap_or_default();
        if let Some((_, why)) = KNOWN_UNREGISTERED.iter().find(|(c, _)| *c == first) {
            println!("known bug: a row runs {line:?}, the browser has no {first:?} ({why})");
            continue;
        }
        if !names.iter().any(|n| n == first) {
            fails.push(format!("a row runs {line:?}: no command {first:?}"));
        }
    }
    assert!(
        fails.is_empty(),
        "{} problems:\n{}\n(reached {} pages, {} lines, {} inputs)\nthe walk:\n{}",
        fails.len(),
        fails.join("\n"),
        w.reached.len(),
        w.lines.len(),
        w.inputs,
        w.trace.join("\n")
    );
    println!(
        "browser by {via:?}: {} pages reached, {} linked, {} lists turned, {} lines, {} inputs",
        w.reached.len(),
        w.linked.len(),
        w.turned,
        w.lines.len(),
        w.inputs
    );
}

#[test]
fn menu_walk_browser_by_keys() {
    walk(Via::Keys);
}

#[test]
fn menu_walk_browser_by_pad() {
    walk(Via::Pad);
}

#[test]
fn menu_walk_browser_by_touch() {
    walk(Via::Touch);
}

/// Spec 14I (v-next): every page by the VR controllers alone (WebXR's
/// controller state through the shared controller gamepad).
#[test]
fn menu_walk_browser_by_vr() {
    walk(Via::Vr);
}

/// Spec 14I stage 2: the VR laser pointer in the browser's menu (WebXR's
/// path through the shared pointer and controller gamepad): the dot
/// focuses, a pull opens a page, a drag steps a value, the right stick
/// neither rides nor moves the focus while the menu is open.
#[test]
fn the_laser_pointer_selects_in_the_browser_menu() {
    let mut app = app();
    let problems = menu_walk::vr_laser(&mut app);
    assert!(problems.is_empty(), "{problems:#?}");
}

/// The commands not run without arguments in the walk, and why (the
/// browser's glue has no network natively, so only hardware is left).
const SKIP: &[(&str, &str)] = &[];

/// Every console command of the browser app: `--help` prints a usage (its
/// subcommands' too), a run without arguments does not panic.
#[test]
fn console_walk_browser() {
    let runs = menu_walk::console_walk(&app, SKIP);
    let subs: usize = runs.iter().map(|r| r.subcommands.len()).sum();
    let fails: Vec<String> = runs
        .iter()
        .flat_map(|r| {
            r.panic
                .iter()
                .map(|p| format!("{} panicked: {p}", r.name))
                .chain(
                    r.no_help
                        .iter()
                        .map(|n| format!("{n}: --help printed no usage")),
                )
                .collect::<Vec<_>>()
        })
        .collect();
    println!(
        "browser: {} commands, {subs} subcommands, {} not run",
        runs.len(),
        runs.iter().filter(|r| r.skipped.is_some()).count()
    );
    assert!(runs.len() > 150, "{} commands", runs.len());
    assert!(fails.is_empty(), "{fails:#?}");
}
