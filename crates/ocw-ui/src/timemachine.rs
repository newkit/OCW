//! World time and the time machine in both apps (spec §14 Phase 9, S1 /
//! S3; shared since Phase 10 B6): the session clock from the server
//! (predicted by `ClientCore`), the time zone of the rider's place in the
//! world (decision Q1), the sky for the renderer
//! ([`ocw_render::RideView::sky`]), the HUD clock, the console command
//! `time` and the World → Time page ([`TimeMachine`]; its rows:
//! `ocw_client::menu::time`).
//!
//! The zone of the place: the world package's `TZID` section; for older
//! packages and route files the zone of their origin
//! (`ocw_sky::zone::zone_for`: a region table, else the longitude's
//! nautical zone); rides without a geographic origin (the built-in test
//! routes) are in Vaduz (`ocw_sky::zone::DEFAULT_PLACE`, `Europe/Vaduz`).
//!
//! The server owns the clock and checks who may change it (§6.1): the
//! client asks with a `ClockRequest`; anyone on a local server, the host in
//! a shared ride.

use bevy::prelude::*;
use clap::{Arg, ArgAction, Command};
use ocw_client::client::ClientCore;
pub use ocw_client::menu::time::*;
pub use ocw_client::sky::{hud_label, place_zone};
use ocw_render::RideView;
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, ConsoleState, Permission};
use ocw_render::sky::SkySettings;
use ocw_sky::Zone;
use ocw_sky::machine::{self, ClockChange, TimeCommand};

pub struct TimeMachinePlugin;

impl Plugin for TimeMachinePlugin {
    fn build(&self, app: &mut App) {
        crate::configure_sets(app);
        app.init_resource::<TimeMachine>()
            .init_resource::<WorldPlace>()
            .init_resource::<SkyPlaceOverride>()
            .init_resource::<crate::calendar::CalendarMenu>()
            .add_systems(
                Update,
                (update_sky, crate::calendar::update)
                    .chain()
                    .in_set(crate::ViewExtrasSet),
            );
        register_commands(app);
    }
}

/// What the Time machine page shows, as a resource (every frame).
#[derive(Resource, Debug, Clone, Default, PartialEq, Deref, DerefMut)]
pub struct TimeMachine(pub TimeMachineInfo);

/// The time zone where the rider is (spec 4.7.5 W6): the zone of the
/// rider's position on the map; without one (a test route) the ride's
/// place zone, resolved once per ride.
#[derive(Resource, Debug, Clone)]
pub struct WorldPlace {
    pub zone: Zone,
    /// Where the zone came from ("position", "package", "origin",
    /// "default").
    pub source: &'static str,
    /// The zone of the ride's start place (the package's, its origin's):
    /// the HUD names the zone once the rider is in another one.
    pub start: Zone,
    /// Where the start's zone came from.
    start_source: &'static str,
    /// Package zone id and origin it was resolved for.
    key: (Option<String>, Option<(i64, i64)>),
}

impl Default for WorldPlace {
    fn default() -> Self {
        let (zone, source) = place_zone(None, None);
        Self {
            start: zone.clone(),
            start_source: source,
            zone,
            source,
            key: (None, None),
        }
    }
}

/// A made-up position for the sky and the HUD's zone (`sky.at LAT LON`,
/// a developer command: tests and pictures of a ride across a zone
/// border where no world is built yet); `None`: the rider's own.
#[derive(Resource, Debug, Clone, Copy, Default)]
pub struct SkyPlaceOverride(pub Option<(f64, f64)>);

fn update_sky(world: &mut World) {
    let now = crate::now(world);
    let package = world.get_resource::<ocw_render::package::PackageWorld>();
    let pkg_zone = package.and_then(|p| p.home().time_zone.clone());
    let origin = package
        .map(|p| p.home().origin)
        .or_else(|| crate::client(world).and_then(|c| c.geo_origin()));
    let key = (
        pkg_zone.clone(),
        origin.map(|(a, b)| ((a * 1e4) as i64, (b * 1e4) as i64)),
    );
    if world.resource::<WorldPlace>().key != key {
        let (zone, source) = place_zone(pkg_zone.as_deref(), origin);
        info!(zone = zone.id(), source, "world time zone");
        *world.resource_mut::<WorldPlace>() = WorldPlace {
            start: zone.clone(),
            start_source: source,
            zone,
            source,
            key,
        };
    }
    let floor = world
        .get_resource::<SkySettings>()
        .map_or(ocw_sky::light::DEFAULT_NIGHT_FLOOR, |s| s.night_floor);
    let made_up = world.get_resource::<SkyPlaceOverride>().and_then(|o| o.0);
    let position = made_up.or_else(|| {
        world
            .get_resource::<RideView>()
            .and_then(|v| v.position)
            .map(|p| (p.0, p.1))
    });
    // The zone where the rider is (spec 4.7.5 W6), looked up again only
    // when it changes (a zone border crossed).
    let here = ocw_client::sky::position_zone_id(position);
    {
        let p = world.resource::<WorldPlace>();
        let want = here.as_deref().unwrap_or(p.start.id());
        if p.zone.id() != want {
            let zone = match &here {
                Some(id) => Zone::get(id).ok(),
                None => Some(p.start.clone()),
            };
            if let Some(zone) = zone {
                let source = if here.is_some() {
                    "position"
                } else {
                    p.start_source
                };
                info!(zone = zone.id(), source, "time zone where the rider is");
                let mut p = world.resource_mut::<WorldPlace>();
                p.zone = zone;
                p.source = source;
            }
        }
    }
    let (zone, start) = {
        let p = world.resource::<WorldPlace>();
        (p.zone.clone(), p.start.clone())
    };
    let prev = world.resource::<TimeMachine>().0.clone();
    let latlon = match (
        made_up,
        world.get_resource::<RideView>(),
        crate::client(world),
    ) {
        (Some(at), _, _) => at,
        (None, Some(v), Some(c)) => place_latlon(v, c),
        _ => ocw_sky::zone::DEFAULT_PLACE,
    };
    let out = {
        let Some(mut client) = crate::client_mut(world) else {
            return;
        };
        refresh(&mut client, now, &zone, latlon, floor, &prev)
    };
    let Some((mut sky, info)) = out else {
        if let Some(mut view) = world.get_resource_mut::<RideView>()
            && view.sky.is_some()
        {
            view.sky = None;
        }
        return;
    };
    // Ridden into another zone than the start's: the HUD names it.
    sky.hud = ocw_client::sky::hud_in_zone(&sky.hud, &zone, &start, sky.sky.instant);
    if let Some(mut view) = world.get_resource_mut::<RideView>() {
        view.sky = Some(sky);
    }
    let mut tm = world.resource_mut::<TimeMachine>();
    if tm.0 != info {
        tm.0 = info;
    }
}

/// Runs `time ARGS`: shows the clock or asks the server for a change.
fn run_time(world: &mut World, args: &[&str]) -> Result<String, String> {
    let cmd = machine::parse(args)?;
    let now = crate::now(world);
    let (zone, zone_from) = {
        let p = world.resource::<WorldPlace>();
        (p.zone.clone(), p.source)
    };
    let latlon = {
        let view = world.resource::<RideView>();
        let client = crate::client(world).ok_or("not riding")?;
        place_latlon(view, client)
    };
    let (ms, clock, may) = {
        let mut c = crate::client_mut(world).ok_or("not riding")?;
        let ms = c.world_ms(now);
        (ms, c.clock_info().copied(), c.may_change_clock())
    };
    let Some(ms) = ms else {
        return Err("no world clock yet (the server sends it when you join)".into());
    };
    if cmd == TimeCommand::Show {
        let sun = ocw_sky::sun::position(ms, latlon.0, latlon.1);
        let moon = ocw_sky::moon::position(ms, latlon.0, latlon.1);
        return Ok(format!(
            "{} ({}, zone from the {}), {}; sun {:.1}° high, azimuth {:.0}°; moon {:.0} % ({}) {:.1}° high, azimuth {:.0}°; set by {}",
            long_time(&zone, ms),
            zone.id(),
            zone_from,
            clock.map_or("real, x1".into(), |c| {
                let speed = ocw_sky::clock::speed_label(c.speed, c.paused);
                format!("{}, {speed}", c.mode.name())
            }),
            sun.elevation_deg,
            sun.azimuth_deg,
            moon.illuminated * 100.0,
            moon.phase_name(),
            moon.elevation_deg,
            moon.azimuth_deg,
            control_label(clock.as_ref(), may)
        ));
    }
    if !may {
        return Err(format!(
            "{} sets the time of this ride",
            control_label(clock.as_ref(), false)
        ));
    }
    // A season: the date of its day at the place (spec §14 Phase 9 S9b,
    // decision Q11), the time of day kept.
    if let TimeCommand::Season(pick) = cmd {
        let (change, d) = crate::calendar::season_change(world, pick, ms, &zone)?;
        crate::send(world, ClientCore::clock_message(change));
        let name = match pick {
            ocw_sky::machine::SeasonPick::Season(s) => s.label().to_lowercase(),
            ocw_sky::machine::SeasonPick::Day(n) => format!("day {n}"),
        };
        return Ok(match change {
            ClockChange::Fixed(at) => format!(
                "time: {} ({name} at your place, {})",
                long_time(&zone, at),
                ocw_sky::calendar::short_date(d)
            ),
            _ => String::new(),
        });
    }
    let change = machine::resolve(&cmd, ms, &zone, latlon.0, latlon.1)?.expect("not Show");
    if let TimeCommand::Preset(p) = cmd {
        world.resource_mut::<TimeMachine>().preset = Some(p);
    }
    crate::send(world, ClientCore::clock_message(change));
    Ok(match change {
        ClockChange::Fixed(at) => format!("time: {}", long_time(&zone, at)),
        _ => String::new(),
    })
}

fn register_commands(app: &mut App) {
    app.console_command(ConsoleCommand::new(
        // A user command (spec §14 Phase 9, 9D): the server decides who may
        // change the time (solo: you; a shared ride: the host).
        Permission::User,
        Command::new("time")
            .about("World time at your place in the world, and the time machine")
            .long_about(machine::USAGE)
            .arg(
                Arg::new("args")
                    .num_args(0..)
                    .allow_hyphen_values(true)
                    .action(ArgAction::Append),
            ),
        |world, m| {
            let args: Vec<&str> = m
                .get_many::<String>("args")
                .map(|v| v.map(String::as_str).collect())
                .unwrap_or_default();
            let out = run_time(world, &args);
            if let Err(e) = &out {
                world
                    .resource_mut::<ConsoleState>()
                    .print(format!("time: {e}"));
                return Err(e.clone());
            }
            out
        },
    ))
    // A made-up position for the sky and the HUD's zone (spec 4.7.5 W6):
    // tests and pictures of a ride across a zone border.
    .console_command(ConsoleCommand::new(
        Permission::Dev,
        Command::new("sky.at")
            .about("The sky and the HUD's time zone as at LAT LON (a made-up position; no arguments: the rider's own again)")
            .arg(Arg::new("lat").allow_negative_numbers(true))
            .arg(Arg::new("lon").allow_negative_numbers(true)),
        |world, m| {
            let num = |k: &str| m.get_one::<String>(k).map(|v| v.parse::<f64>());
            let at = match (num("lat"), num("lon")) {
                (Some(Ok(lat)), Some(Ok(lon)))
                    if (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon) =>
                {
                    Some((lat, lon))
                }
                (None, None) => None,
                _ => return Err("sky.at LAT LON (degrees), or no arguments".into()),
            };
            world.resource_mut::<SkyPlaceOverride>().0 = at;
            Ok(match at {
                Some((lat, lon)) => format!(
                    "sky at {lat:.4}, {lon:.4} ({})",
                    ocw_sky::zone::zone_for(lat, lon)
                ),
                None => "sky at the rider".into(),
            })
        },
    ))
    // Tab completion (spec §2.9): the presets and the time machine's words.
    .console_values("time", "args", |_, q| {
        let before: Vec<&str> = q.before.iter().map(String::as_str).collect();
        ocw_sky::machine::completions(&before)
    });
}
