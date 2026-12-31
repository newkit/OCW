//! The rider profiles' console commands (`riders.list`, `riders.add`,
//! `riders.edit`, `riders.remove`, `riders.select`; spec 3.2.4, 14 Phase 4,
//! 4N): the menu's rider pages run them. Shared by the desktop (its
//! `ocw.toml [riders]`) and the browser's workshop app (the page's
//! storage, spec 14 Phase 4, 4Q), over [`RiderProfiles`].
//!
//! Without a ride (the workshop app, [`RidersApplyNow`]; the start room,
//! spec 3.2.8) choosing a rider or changing the riding one applies at once;
//! in a ride the riding rider stays until the next start.

use bevy::prelude::*;
use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};
use ocw_client::riders::{Rider, RiderEdit, Riders};
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, Permission};

use crate::profiles::RiderProfiles;

/// Registers the `riders.*` commands.
pub struct RiderCommandsPlugin;

impl Plugin for RiderCommandsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<RiderProfiles>();
        register_commands(app);
    }
}

/// An app without a ride (the workshop app, 4Q): the chosen rider rides
/// at once, and edits of the riding rider show at once.
#[derive(Resource, Debug, Clone, Copy, Default)]
pub struct RidersApplyNow;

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

/// Without a ride the riders' commands apply at once ([`RidersApplyNow`],
/// the start room); not while the account's rider is the riding one (signed in, W5b).
fn applies_now(world: &World) -> bool {
    (world.contains_resource::<RidersApplyNow>() || crate::room::in_room(world))
        && !crate::profiles::account_rider(world)
}

/// The rider of the workshop's *Name, height, weight* (spec 14 Phase 4, 4T):
/// who rides now, as their profile has them (in a ride a new weight waits
/// for the next one).
pub(crate) fn own_rider(world: &World) -> Rider {
    let riding = crate::profiles::local_rider(world);
    if crate::profiles::account_rider(world) {
        return riding;
    }
    world
        .get_resource::<RiderProfiles>()
        .and_then(|p| Some(p.riders.riders[p.riders.find(&riding.name)?].clone()))
        .unwrap_or(riding)
}

/// What that page says beside its rows.
pub(crate) fn own_note(world: &World) -> Option<String> {
    if let Err(why) = crate::workshop::locked(world) {
        return Some(why);
    }
    if crate::client(world).is_some() {
        return Some("A new name and weight count from the next ride.".into());
    }
    None
}

/// `riders.own`: changes who rides now – the account's rider (it goes up to
/// the account), their profile, or, for the default rider, a new profile
/// that takes their garage and look along.
fn edit_own(world: &mut World, edit: RiderEdit) -> Result<String, String> {
    crate::workshop::locked(world)?;
    if edit.name.is_some() {
        let in_event = crate::client(world).is_some_and(|c| c.in_running_event());
        ocw_core::name::rename_allowed(false, in_event)?;
    }
    let account = crate::profiles::account_rider(world);
    let now = applies_now(world) || account;
    let mut p = world.resource_mut::<RiderProfiles>();
    let from = p.riding.name.clone();
    let r = if account {
        let mut own = Riders {
            active: None,
            riders: vec![p.riding.clone()],
        };
        own.edit(&from, edit)?
    } else {
        let mut riders = p.riders.clone();
        let mut name = from.clone();
        if riders.find(&name).is_none() {
            let mut r = p.riding.clone();
            if ocw_core::name::check(&r.name).is_err() {
                r.name = riders.new_name();
            }
            name.clone_from(&r.name);
            riders.add(r)?;
            riders.select(&name)?;
        }
        let r = riders.edit(&name, edit)?;
        p.riders = riders;
        if p.path.is_some() {
            p.save()?;
        }
        r
    };
    if now {
        p.riding = r.clone();
    } else {
        // (Name and height are looks; the physics keep the weight the ride
        // began with.)
        p.riding.name.clone_from(&r.name);
        p.riding.height_cm = r.height_cm;
    }
    crate::workshop::rename_garage(world, &from, &r.name)?;
    Ok(format!("{}: {}", r.name, r.summary()))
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

/// Registers `riders.own` (every app with the workshop has it, the browser
/// app without rider profiles too).
pub(crate) fn register_own(app: &mut App) {
    app.console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("riders.own")
            .about(
                "Change the rider who rides now: name, height, weight (the workshop's Rider tab)",
            )
            .arg(
                Arg::new("rename")
                    .long("rename")
                    .value_name("NEW")
                    .help("New name"),
            )
            .arg(
                Arg::new("height")
                    .long("height")
                    .value_name("CM")
                    .value_parser(value_parser!(f64))
                    .help("Body height in cm"),
            )
            .arg(
                Arg::new("weight")
                    .long("weight")
                    .value_name("KG")
                    .value_parser(value_parser!(f64))
                    .help("Body weight in kg (30 to 200)"),
            ),
        |world, m| {
            let edit = RiderEdit {
                name: m.get_one::<String>("rename").cloned(),
                weight_kg: m.get_one::<f64>("weight").copied(),
                height_cm: m.get_one::<f64>("height").map(|h| Some(*h)),
                ..RiderEdit::default()
            };
            if edit == RiderEdit::default() {
                let r = own_rider(world);
                return Ok(format!("{}: {}", r.name, r.summary()));
            }
            edit_own(world, edit)
        },
    ));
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
            let now = applies_now(world);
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
            if now {
                p.ride_a_profile();
            }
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
                    && crate::client(world).is_some_and(|c| c.in_running_event());
                ocw_core::name::rename_allowed(false, in_event)?;
            }
            let bike_changed = edit.bike.is_some()
                || edit.frame.is_some()
                || edit.jersey.is_some()
                || edit.helmet.is_some()
                || edit.pattern.is_some();
            let now = applies_now(world);
            let account = crate::profiles::account_rider(world);
            let mut p = world.resource_mut::<RiderProfiles>();
            let rides = p.riding.name.eq_ignore_ascii_case(&name);
            let r = p.riders.edit(&name, edit)?;
            p.save()?;
            let from = p.riding.name.clone();
            if now && rides {
                p.riding = r.clone();
            } else if rides && !account {
                // (Their garage goes with them, below.)
                p.riding.name.clone_from(&r.name);
            } else if now {
                p.ride_a_profile();
            }
            let from = if rides { from } else { name.clone() };
            crate::workshop::rename_garage(world, &from, &r.name)?;
            let p = world.resource::<RiderProfiles>();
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
            let now = applies_now(world);
            let mut p = world.resource_mut::<RiderProfiles>();
            let r = p.riders.remove(name)?;
            p.save()?;
            if now {
                p.ride_a_profile();
            }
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
            let now = applies_now(world);
            let mut p = world.resource_mut::<RiderProfiles>();
            let r = p.riders.select(name)?;
            p.save()?;
            if now && !p.riders.riders.is_empty() {
                p.riding = p.riders.active();
            }
            Ok(format!(
                "riding as {} ({}){}",
                r.name,
                r.summary(),
                p.next_start_note()
            ))
        },
    ));
}
