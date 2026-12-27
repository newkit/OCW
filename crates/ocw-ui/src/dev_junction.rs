//! A made-up junction choice (`dev.junction N`, tests and pictures): the
//! fan with N exits as at a real junction, on any ride – the built-in test
//! routes have none. A tap on an arrow chooses that exit here too
//! ([`crate::touch`]); keys, the server and the ride know nothing of it.

use bevy::prelude::*;
use clap::{Arg, ArgAction, Command};
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, Permission};
use ocw_render::{ExitView, JunctionView, RideView};

/// The made-up choice in place of the ride's.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct MadeUpJunction(pub Option<JunctionView>);

/// Exits' turn angles (degrees), leftmost first.
const ANGLES: [&[f64]; 5] = [
    &[-90.0, 0.0],
    &[-90.0, 0.0, 90.0],
    &[-90.0, -45.0, 0.0, 90.0],
    &[-90.0, -45.0, 0.0, 45.0, 90.0],
    &[-135.0, -90.0, -45.0, 0.0, 90.0, 180.0],
];
const STREETS: [&str; 6] = [
    "Elm Street",
    "Long Mill Lane",
    "Harbour Road",
    "Church Walk",
    "Station Road",
    "Orchard Way",
];

/// The fewest and the most exits of `dev.junction`.
pub const EXITS: std::ops::RangeInclusive<usize> = 2..=6;

/// A junction with `exits` made-up exits 80 m ahead, straight on chosen.
pub fn made_up(exits: usize, locked: bool) -> JunctionView {
    let n = exits.clamp(*EXITS.start(), *EXITS.end());
    let angles = ANGLES[n - EXITS.start()];
    let straight = angles.iter().position(|a| *a == 0.0).unwrap_or(0);
    JunctionView {
        distance_m: 80.0,
        exits: angles
            .iter()
            .zip(STREETS)
            .map(|(a, name)| ExitView {
                angle_deg: *a,
                name: name.into(),
                dead_end: false,
                unpaved: false,
                steep: false,
                not_built: false,
            })
            .collect(),
        selected: straight,
        default: straight,
        locked,
        route: None,
    }
}

/// A tap on exit `i` while the made-up choice shows: whether it took it.
pub fn choose(world: &mut World, i: usize) -> bool {
    let Some(mut made) = world.get_resource_mut::<MadeUpJunction>() else {
        return false;
    };
    let Some(j) = made.0.as_mut() else {
        return false;
    };
    if !j.locked && i < j.exits.len() {
        j.selected = i;
    }
    true
}

fn show(made: Res<MadeUpJunction>, mut view: ResMut<RideView>, mut on: Local<bool>) {
    if made.0.is_some() || *on {
        // (Off: gone at once; a free ride writes its own every frame, a
        // route none.)
        view.junction.clone_from(&made.0);
    }
    *on = made.0.is_some();
}

pub(crate) fn plugin(app: &mut App) {
    app.init_resource::<MadeUpJunction>()
        .add_systems(
            Update,
            show.after(crate::RideViewSet)
                .before(crate::ViewExtrasSet)
                .before(ocw_render::navi_map::MapFitSet)
                .before(crate::touch::touch_steer)
                .run_if(resource_exists::<RideView>),
        )
        .console_command(ConsoleCommand::new(
            Permission::Dev,
            Command::new("dev.junction")
                .about("Dev (tests, pictures): show a made-up junction choice with 2 to 6 exits, a tap chooses; off: the ride's own again")
                .arg(Arg::new("exits").value_parser(["2", "3", "4", "5", "6", "off"]).required(true))
                .arg(Arg::new("locked").long("locked").action(ArgAction::SetTrue).help("too late to change")),
            |world, m| {
                let n = m
                    .get_one::<String>("exits")
                    .and_then(|n| n.parse::<usize>().ok());
                let junction = n.map(|n| made_up(n, m.get_flag("locked")));
                world.insert_resource(MadeUpJunction(junction));
                Ok(match n {
                    Some(n) => format!("a made-up junction with {n} exits"),
                    None => "the ride's own junctions".into(),
                })
            },
        ));
}
