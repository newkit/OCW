//! The riding rider's portrait in both apps (spec 9.2.1 P1): the console
//! command `portrait [PATH] [--helmet] [--exit]` renders the portrait
//! scene (`ocw_render::portrait`) of the riding rider – the look and the
//! worn kit, the helmet off unless `--helmet` (Q3 (c): default off, as on
//! the account) – and writes the 512 px PNG to PATH, or without one hands
//! it to the app's [`ShotSink`] (the browser: a download, or the
//! activities folder the rider chose). `ocw-desktop --portrait OUT.png`
//! is `portrait OUT.png --exit`.

use std::path::PathBuf;

use bevy::prelude::*;
use ocw_assets::parts::Slot;
use ocw_core::RiderLook;
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, ConsoleState, Permission};
use ocw_render::portrait::{PORTRAIT_SIZE, PortraitPlugin, PortraitRequest, Portraits};
use ocw_render::stamp::ShotSink;

/// The worn kit's rider variants of `garage` (the kit that is not the
/// free base kit, as the changing corner shows it).
pub fn worn_models(garage: &crate::workshop::wallet::Garage) -> Vec<String> {
    let cat = ocw_assets::shipped::catalogue();
    Slot::KIT
        .into_iter()
        .filter_map(|s| {
            let p = garage.kit_on(cat, s)?;
            (!p.is_base()).then(|| p.model.clone())
        })
        .collect()
}

/// What the portrait of the riding rider shows: the look, the worn kit
/// (with `helmet-off` unless `helmet`), and the look hash its files carry
/// (`ocw_account_api::portrait::look_hash`).
pub fn riding_portrait(world: &World, helmet: bool) -> (RiderLook, Vec<String>, String) {
    let rider = crate::profiles::local_rider(world);
    let mut kit = world
        .get_resource::<crate::workshop::WorkshopState>()
        .and_then(|s| s.wallet.get(&rider.name))
        .map(worn_models)
        .unwrap_or_default();
    if !helmet {
        kit.push(ocw_assets::rider::HELMET_OFF.to_string());
    }
    let json = serde_json::to_value(&rider).unwrap_or_default();
    let hash = ocw_account_api::portrait::look_hash(&json, &kit);
    (rider.look(), kit, hash)
}

/// Portraits asked for by the command and where they go.
#[derive(Resource, Default)]
struct Asked {
    next: u64,
    waiting: Vec<(u64, Target)>,
}

struct Target {
    path: Option<PathBuf>,
    name: String,
    exit: bool,
}

/// The `portrait` command and the portrait scene.
pub struct PortraitCommandPlugin;

impl Plugin for PortraitCommandPlugin {
    fn build(&self, app: &mut App) {
        use clap::{Arg, ArgAction, Command};
        if !app.is_plugin_added::<PortraitPlugin>() {
            app.add_plugins(PortraitPlugin);
        }
        app.init_resource::<Asked>()
            .add_systems(Last, deliver)
            .console_command(ConsoleCommand::new(
                Permission::User,
                Command::new("portrait")
                    .about("Render the riding rider's portrait (head and shoulders, transparent background, 512 px PNG; spec 9.2.1) into PATH, or download it")
                    .arg(Arg::new("path").help("a .png file (the desktop); without it the browser downloads it"))
                    .arg(
                        Arg::new("helmet")
                            .long("helmet")
                            .action(ArgAction::SetTrue)
                            .help("keep the helmet on (default: off, as on the account)"),
                    )
                    .arg(
                        Arg::new("exit")
                            .long("exit")
                            .action(ArgAction::SetTrue)
                            .help("quit the app once it is written (ocw-desktop --portrait)"),
                    ),
                |world, m| {
                    let path = m.get_one::<String>("path").map(PathBuf::from);
                    if path.is_none() && !world.contains_resource::<ShotSink>() {
                        return Err("give a file: portrait OUT.png".into());
                    }
                    let (look, kit, hash) = riding_portrait(world, m.get_flag("helmet"));
                    let mut asked = world.resource_mut::<Asked>();
                    asked.next += 1;
                    let id = asked.next;
                    asked.waiting.push((
                        id,
                        Target {
                            path: path.clone(),
                            name: format!("OCW-portrait-{hash}.png"),
                            exit: m.get_flag("exit"),
                        },
                    ));
                    world
                        .resource_mut::<Portraits>()
                        .request(PortraitRequest { id, look, kit });
                    Ok(format!(
                        "rendering the portrait ({hash}){}",
                        path.map(|p| format!(" into {}", p.display()))
                            .unwrap_or_default()
                    ))
                },
            ));
    }
}

fn deliver(world: &mut World) {
    let done = world.resource_mut::<Portraits>().take_done();
    for px in done {
        let Some(t) = ({
            let mut asked = world.resource_mut::<Asked>();
            asked
                .waiting
                .iter()
                .position(|(id, _)| *id == px.id)
                .map(|i| asked.waiting.remove(i).1)
        }) else {
            continue;
        };
        let said = match ocw_render::portrait::encode_png(&px.rgba, PORTRAIT_SIZE) {
            Err(e) => format!("portrait: {e}"),
            Ok(png) => match &t.path {
                Some(p) => match std::fs::write(p, &png) {
                    Ok(()) => format!("portrait saved to {} ({} frames)", p.display(), px.frames),
                    Err(e) => format!("portrait: {}: {e}", p.display()),
                },
                None => match world.get_resource::<ShotSink>() {
                    Some(sink) => format!("portrait: {}", (sink.0)(&t.name, png)),
                    None => "portrait: nowhere to save it".into(),
                },
            },
        };
        info!("{said}");
        if let Some(mut c) = world.get_resource_mut::<ConsoleState>() {
            c.print(said);
        }
        if t.exit {
            world.write_message(AppExit::Success);
        }
    }
}
