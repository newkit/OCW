//! A steering plate in both apps (spec 3.4.3, the Elite Sterzo Smart):
//! the settings (`steering.sensitivity`, `steering.dead_zone`,
//! `steering.invert`, `steering.calibrations`) into the ride client's
//! [`ocw_client::steering::Steerer`] whenever they change, a finished
//! calibration saved back, and the console commands the Devices menu's
//! Steering page runs:
//!
//! - `steer.status` – link, bar and wheel angle, centre, battery,
//!   calibration;
//! - `steer.calibrate [start|cancel|status]` – the guided calibration;
//! - `steer.centre` – the bars' position now is straight (this ride);
//! - `steer.sensitivity PCT`, `steer.dead_zone DEG`, `steer.invert on|off`
//!   – the settings (saved);
//! - `steer.licence` – the answer table's MIT notice (pycycling);
//! - `dev.steer DEG | off` (Dev) – a simulated plate: this raw angle at
//!   33 Hz into the client, for scenes and tests.
//!
//! The angle itself is applied by the apps' `send_steer`
//! (`ClientCore::apply_steering_device`) right before the steering intent
//! goes out.

use bevy::prelude::*;
use clap::{Arg, Command};
use ocw_client::settings::Value;
use ocw_client::steering::{
    self, Calibrations, DEAD_ZONE_CHOICES, SETTING_CALIBRATIONS, SETTING_DEAD_ZONE, SETTING_INVERT,
    SETTING_SENSITIVITY, SteerSettings,
};
use ocw_devices::DeviceEvent;
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, Permission};

pub struct SteeringPlugin;

/// `dev.steer`: the simulated plate's raw angle, and when it sent last.
#[derive(Resource, Debug, Default, Clone, Copy)]
pub struct SimPlate {
    pub angle_deg: Option<f64>,
    last_s: Option<f64>,
}

impl Plugin for SteeringPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<SimPlate>().add_systems(
            Update,
            (sim_plate, sync_settings).before(crate::RideViewSet),
        );
        register_commands(app);
        // The steering debug log (spec 5.2.1 *Steering debug log*).
        if !app.is_plugin_added::<crate::steering_log::SteeringLogPlugin>() {
            app.add_plugins(crate::steering_log::SteeringLogPlugin);
        }
    }
}

/// The rider's steering settings from the registry.
pub fn settings_of(s: &ocw_client::settings::Settings) -> SteerSettings {
    let d = SteerSettings::default();
    SteerSettings {
        sensitivity_pct: match s.get(SETTING_SENSITIVITY) {
            Ok(Value::Int(v)) => v as f64,
            _ => d.sensitivity_pct,
        },
        dead_zone_deg: s
            .get(SETTING_DEAD_ZONE)
            .ok()
            .and_then(|v| v.to_string().parse().ok())
            .unwrap_or(d.dead_zone_deg),
        invert: matches!(s.get(SETTING_INVERT), Ok(Value::Bool(true))),
    }
}

/// Keeps the client's plate settings and calibrations in step with the
/// registry, and saves a finished calibration.
fn sync_settings(world: &mut World) {
    let saved = {
        let Some(mut c) = crate::client_mut(world) else {
            return;
        };
        c.steerer_mut()
            .take_calibrations_changed()
            .then(|| c.steerer().calibrations_text())
    };
    if let Some(text) = saved {
        crate::settings::save_setting(world, SETTING_CALIBRATIONS, &text);
    }
    let Some(us) = world.get_resource::<crate::settings::UserSettings>() else {
        return;
    };
    let wanted = settings_of(&us.settings);
    let text = us
        .settings
        .get(SETTING_CALIBRATIONS)
        .map(|v| v.to_string())
        .unwrap_or_default();
    let Some(mut c) = crate::client_mut(world) else {
        return;
    };
    if c.steerer().settings() != wanted.clamped() {
        c.steerer_mut().set_settings(wanted);
    }
    if Calibrations::parse(&text).to_text() != c.steerer().calibrations_text() {
        c.steerer_mut().set_calibrations_text(&text);
    }
}

/// `dev.steer`: the simulated plate sends its angle at 33 Hz.
fn sim_plate(world: &mut World) {
    let sim = *world.resource::<SimPlate>();
    let Some(angle) = sim.angle_deg else {
        return;
    };
    let now = crate::now(world);
    if sim.last_s.is_some_and(|l| now - l < 1.0 / 33.0) {
        return;
    }
    world.resource_mut::<SimPlate>().last_s = Some(now);
    if let Some(mut c) = crate::client_mut(world) {
        c.on_device_event(DeviceEvent::Steering {
            angle_deg: angle,
            timestamp: std::time::Duration::from_secs_f64(now.max(0.0)),
        });
    }
}

fn register_commands(app: &mut App) {
    app.console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("steer.status").about(
            "The steering plate: link, bar and wheel angle, centre, battery and calibration",
        ),
        |world, _| {
            let now = crate::now(world);
            let c = crate::client(world).ok_or("not riding")?;
            Ok(c.steerer().status(now))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("steer.calibrate")
            .about("Calibrate the steering plate: hold the bars straight, then fully left, then fully right (2 s each, still); start, cancel or status")
            .arg(
                Arg::new("what")
                    .value_parser(["start", "cancel", "status"])
                    .default_value("start"),
            ),
        |world, m| {
            let what = m.get_one::<String>("what").map(String::as_str);
            let mut c = crate::client_mut(world).ok_or("not riding")?;
            match what {
                Some("cancel") => Ok(if c.steerer_mut().cancel_calibration() {
                    "calibration cancelled".into()
                } else {
                    "no calibration running".into()
                }),
                Some("status") => Ok(c
                    .steerer()
                    .calibration_state()
                    .map_or("no calibration yet".into(), |s| s.text())),
                _ => {
                    c.steerer_mut().start_calibration()?;
                    Ok(steering::CalStep::Straight.prompt().into())
                }
            }
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("steer.centre")
            .about("The steering plate's bars as they are now are straight (for this ride)"),
        |world, _| {
            let mut c = crate::client_mut(world).ok_or("not riding")?;
            let at = c
                .steerer_mut()
                .centre_now()
                .ok_or("no steering plate angle yet")?;
            Ok(format!("centre at {at:+.1} deg"))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("steer.sensitivity")
            .about("Steering plate sensitivity in percent (50-200; 100 = realistic)")
            .arg(
                Arg::new("pct")
                    .required(true)
                    .value_parser(clap::value_parser!(i64).range(
                        steering::SENSITIVITY_MIN..=steering::SENSITIVITY_MAX,
                    )),
            ),
        |world, m| {
            let v = *m.get_one::<i64>("pct").expect("required");
            crate::settings::save_setting(world, SETTING_SENSITIVITY, &v.to_string());
            Ok(format!("steering sensitivity {v} %"))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("steer.dead_zone")
            .about("Steering plate dead zone in degrees (0-6 in 0.5 steps)")
            .arg(Arg::new("deg").required(true).value_parser(DEAD_ZONE_CHOICES)),
        |world, m| {
            let v = m.get_one::<String>("deg").expect("required").clone();
            crate::settings::save_setting(world, SETTING_DEAD_ZONE, &v);
            Ok(format!("steering dead zone {v} deg"))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("steer.invert")
            .about("Invert the steering plate (bars left steer right): on or off")
            .arg(Arg::new("on").required(true).value_parser(["on", "off"])),
        |world, m| {
            let v = m.get_one::<String>("on").expect("required").clone();
            crate::settings::save_setting(world, SETTING_INVERT, &v);
            Ok(format!("steering invert {v}"))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("steer.forget")
            .about("Forget the steering plate (Devices -> Steering -> Disconnect and forget): the ride stops using it; with its device id it is also disconnected and forgotten (devices.forget)")
            .arg(Arg::new("device")),
        |world, m| {
            if let Some(mut c) = crate::client_mut(world) {
                c.steerer_mut().forget();
            }
            if world.get_resource::<SimPlate>().is_some() {
                world.resource_mut::<SimPlate>().angle_deg = None;
            }
            match m.get_one::<String>("device") {
                Some(id) => {
                    world
                        .resource_mut::<ocw_render::console::ConsoleState>()
                        .queue(format!("devices.forget {id}"));
                    Ok(format!("forgetting the steering plate {id}"))
                }
                None => Ok("the steering plate is forgotten".into()),
            }
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("steer.licence")
            .about("The licence of the steering plate's answer table (pycycling, MIT)"),
        |_, _| Ok(ocw_devices::gatt::sterzo::TABLE_NOTICE.into()),
    ))
    .console_command(ConsoleCommand::new(
        Permission::Dev,
        Command::new("dev.steer")
            .about("A simulated steering plate: this raw bar angle (degrees, negative = left) at 33 Hz, or off")
            .arg(Arg::new("deg").required(true).allow_hyphen_values(true)),
        |world, m| {
            let v = m.get_one::<String>("deg").expect("required");
            if v == "off" {
                world.resource_mut::<SimPlate>().angle_deg = None;
                return Ok("simulated plate off (readings stop: steering lost after 1.5 s)".into());
            }
            let deg: f64 = v.parse().map_err(|_| format!("not an angle: {v}"))?;
            if !(-90.0..=90.0).contains(&deg) {
                return Err("expected -90 to 90 degrees".into());
            }
            world.resource_mut::<SimPlate>().angle_deg = Some(deg);
            Ok(format!("simulated plate at {deg:+.1} deg"))
        },
    ));
}

#[cfg(test)]
mod tests;
