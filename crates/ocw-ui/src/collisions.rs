//! Collisions in both apps (spec §14 Phase 12; shared since Phase 10 B6):
//! the settings
//! `ride.collisions`, `ride.chaotic_bots` (rules the server applies; the
//! host decides in shared rides), `ride.proximity_cue` and
//! `ride.hit_warning` (client-side aids, spec §14 Phase 12D), their console
//! commands, the staged contacts `dev.bump` /
//! `dev.crash` (local server only) and `ride.crashes`, the crash state;
//! damage (spec §14 Phase 12E): `ride.damage` (off by default, Q1),
//! `ride.repair` (mend a puncture now) and `dev.damage` (staged damage,
//! local server only); the HUD's bike and rider status shows while damage
//! can happen – damage and collisions on (no switch of its own since
//! 2026-11-19; the parts and effects since 2026-12-21).

use bevy::prelude::*;
use clap::{Arg, Command};
use ocw_client::client::ClientCore;
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, Permission};

/// The rider's collision settings, kept for the next session (sent to
/// its server after the hello when they differ from the defaults).
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq)]
pub struct CollisionSettings {
    pub collisions: bool,
    pub chaotic_bots: bool,
    pub proximity_cue: bool,
    /// The "last moment" warning (12D; on, proposal v3.22).
    pub hit_warning: bool,
    /// `ride.damage` (12E; Q1: off).
    pub damage: bool,
}

impl Default for CollisionSettings {
    fn default() -> Self {
        // Phase 12 Q1: collisions on; Q3: chaotic bots off; 12D: no aid.
        Self {
            collisions: true,
            chaotic_bots: false,
            proximity_cue: false,
            hit_warning: true,
            damage: false,
        }
    }
}

impl CollisionSettings {
    /// The rules request for a new session's server, if the rules differ
    /// from the servers' defaults.
    pub fn rules_message(&self) -> Option<Vec<u8>> {
        let d = Self::default();
        (self.collisions != d.collisions || self.chaotic_bots != d.chaotic_bots)
            .then(|| ClientCore::rules_message(Some(self.collisions), Some(self.chaotic_bots)))
    }

    /// `ride.damage` for a new session's server, if on (the servers start
    /// with it off, Q1).
    pub fn damage_message(&self) -> Option<Vec<u8>> {
        self.damage.then(|| ClientCore::damage_rules_message(true))
    }
}

fn on_off(m: &clap::ArgMatches) -> bool {
    m.get_one::<String>("on").expect("required") == "on"
}

fn on_off_arg() -> Arg {
    Arg::new("on").required(true).value_parser(["on", "off"])
}

pub fn register_commands(app: &mut App) {
    app.init_resource::<CollisionSettings>()
        .console_command(ConsoleCommand::new(
            Permission::User,
            Command::new("ride.collisions")
                .about("Rider collisions on (soft bumps and crashes; group rides soft bumps only) or off; the host decides in shared rides")
                .arg(on_off_arg()),
            |world, m| {
                let on = on_off(m);
                world.resource_mut::<CollisionSettings>().collisions = on;
                rules(world, Some(on), None)
            },
        ))
        .console_command(ConsoleCommand::new(
            Permission::User,
            Command::new("ride.chaotic_bots")
                .about("Bots that sometimes make mistakes (late reactions, wheel touches) on or off")
                .arg(on_off_arg()),
            |world, m| {
                let on = on_off(m);
                world.resource_mut::<CollisionSettings>().chaotic_bots = on;
                rules(world, None, Some(on))
            },
        ))
        .console_command(ConsoleCommand::new(
            Permission::User,
            Command::new("ride.damage")
                .about("Damage on or off (only with collisions on; the host decides in shared rides); without an argument: the own condition")
                .arg(Arg::new("on").value_parser(["on", "off"])),
            |world, m| {
                let Some(on) = m.get_one::<String>("on").map(|v| v == "on") else {
                    let c = crate::client(world).ok_or("not riding")?;
                    return Ok(c.damage_state().summary(c.rider_id()));
                };
                world.resource_mut::<CollisionSettings>().damage = on;
                let Some(c) = crate::client(world) else {
                    return Ok("applies to the next ride".into());
                };
                if c.rider_id().is_some() && !c.may_change_rules() {
                    return Err("only the host may change the damage rule in this ride".into());
                }
                crate::send(world, ClientCore::damage_rules_message(on));
                Ok(String::new())
            },
        ))
        .console_command(ConsoleCommand::new(
            Permission::User,
            Command::new("ride.repair")
                .about("Stop and mend a puncture now (30 s) instead of riding on slowly"),
            |world, _| {
                send_or_err(world, ClientCore::repair_message())
            },
        ))
        .console_command(ConsoleCommand::new(
            Permission::Dev,
            Command::new("dev.damage")
                .about("Stage damage: rider PCT, a part (front_wheel, rear_wheel, front_tyre, rear_tyre, drivetrain, cockpit, frame) PCT, puncture_front, puncture_rear, chain or reset")
                .arg(Arg::new("target").required(true))
                .arg(
                    Arg::new("percent")
                        .value_parser(clap::value_parser!(f64))
                        .help("The condition in percent (0-100)"),
                ),
            |world, m| {
                let target = m.get_one::<String>("target").expect("required").clone();
                let pct = m.get_one::<f64>("percent").copied().unwrap_or(100.0);
                send_or_err(world, ClientCore::stage_damage_message(&target, pct / 100.0))
            },
        ))
        .console_command(ConsoleCommand::new(
            Permission::User,
            Command::new("ride.proximity_cue")
                .about("A soft sound and a HUD arrow when someone is close beside, in front or behind (never steers)")
                .arg(on_off_arg()),
            |world, m| {
                let on = on_off(m);
                world.resource_mut::<CollisionSettings>().proximity_cue = on;
                if let Some(mut c) = crate::client_mut(world) {
                    c.set_proximity_cue(on);
                }
                Ok(format!("proximity cue {}", if on { "on" } else { "off" }))
            },
        ))
        .console_command(ConsoleCommand::new(
            Permission::User,
            Command::new("ride.hit_warning")
                .about("The \"last moment\" warning: an amber flash about a second before a predicted hit, and when the tyres slide (never steers)")
                .arg(on_off_arg()),
            |world, m| {
                let on = on_off(m);
                world.resource_mut::<CollisionSettings>().hit_warning = on;
                if let Some(mut c) = crate::client_mut(world) {
                    c.set_hit_warning(on);
                }
                Ok(format!("last-moment warning {}", if on { "on" } else { "off" }))
            },
        ))
        .console_command(ConsoleCommand::new(
            Permission::User,
            Command::new("ride.crashes")
                .about("The collision rules in force and the riders down after a crash"),
            |world, _| {
                let now = crate::now(world);
                let c = crate::client(world).ok_or("not riding")?;
                let mut s = format!(
                    "collisions: {}{}",
                    c.collision_mode().label(),
                    if c.chaotic_bots() { ", chaotic bots" } else { "" }
                );
                if let Some(n) = c.crash_notice(now) {
                    s.push_str(&format!("\n{n}"));
                }
                for line in c.crash_feed(now) {
                    s.push_str(&format!("\n{line}"));
                }
                Ok(s)
            },
        ))
        .console_command(ConsoleCommand::new(
            Permission::Dev,
            Command::new("dev.bump")
                .about("Stage a soft bump: the nearest other rider bumps into you from the side"),
            |world, _| stage(world, false),
        ))
        .console_command(ConsoleCommand::new(
            Permission::Dev,
            Command::new("dev.crash")
                .about("Stage a crash: the nearest other rider cuts in front of you (a wheel touch)"),
            |world, _| stage(world, true),
        ))
        .console_command(ConsoleCommand::new(
            Permission::Dev,
            Command::new("dev.tree").about(
                "Stage a crash into a tree (wild mode on first): you are put 8 m before the nearest tree off the road ahead",
            ),
            |world, _| {
                send_or_err(world, ClientCore::stage_tree_message())
            },
        ))
        .console_command(ConsoleCommand::new(
            Permission::Dev,
            Command::new("dev.lamp").about(
                "Stage a bump into a street lamp's pole (wild mode on first): you are put 6 m before the nearest lamp beside the road ahead, riding slowly at it",
            ),
            |world, _| {
                send_or_err(world, ClientCore::stage_lamp_message())
            },
        ))
        .console_command(ConsoleCommand::new(
            Permission::Dev,
            Command::new("dev.house").about(
                "Stage a stop at a house wall (wild mode on first): you are put 5 m before the nearest house wall beside the road ahead, riding slowly at it (then reverse: power below 0 W)",
            ),
            |world, _| {
                send_or_err(world, ClientCore::stage_house_message())
            },
        ));
}

/// Sends the rules to the server (it answers; the change shows in the
/// next snapshot).
fn rules(
    world: &mut World,
    collisions: Option<bool>,
    chaotic: Option<bool>,
) -> Result<String, String> {
    let Some(c) = crate::client(world) else {
        return Ok("applies to the next ride".into());
    };
    if c.rider_id().is_some() && !c.may_change_rules() {
        return Err("only the host may change the collision rules in this ride".into());
    }
    crate::send(world, ClientCore::rules_message(collisions, chaotic));
    // The server confirms.
    Ok(String::new())
}

fn stage(world: &mut World, crash: bool) -> Result<String, String> {
    send_or_err(world, ClientCore::stage_message(crash))
}

/// Sends `msg`; the server answers (printed when it arrives).
fn send_or_err(world: &mut World, msg: Vec<u8>) -> Result<String, String> {
    if crate::send(world, msg) {
        Ok(String::new())
    } else {
        Err("not riding".into())
    }
}

/// `display.camera_shake` (spec §14 Phase 12C): the chase camera's short
/// shake after a crash or a hard bump; on by default, off for motion
/// comfort (the kiosk's show mode turns it off).
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq)]
pub struct CameraShake(pub bool);

impl Default for CameraShake {
    fn default() -> Self {
        Self(true)
    }
}

/// `camera.shake [on|off]` (a toggle without an argument).
pub fn register_camera_shake(app: &mut App) {
    app.init_resource::<CameraShake>()
        .console_command(ConsoleCommand::new(
            Permission::User,
            Command::new("camera.shake")
                .about("The chase camera's short shake after a crash or a hard bump (off for motion comfort)")
                .arg(Arg::new("state").value_parser(["on", "off"])),
            |world, m| {
                let mut s = world.resource_mut::<CameraShake>();
                s.0 = match m.get_one::<String>("state").map(String::as_str) {
                    Some("on") => true,
                    Some("off") => false,
                    _ => !s.0,
                };
                Ok(format!("camera shake {}", if s.0 { "on" } else { "off" }))
            },
        ));
}

/// The collision and damage commands, the riding aids and `camera.shake`.
pub struct CollisionsPlugin;

impl Plugin for CollisionsPlugin {
    fn build(&self, app: &mut App) {
        register_commands(app);
        if !app.world().contains_resource::<CameraShake>() {
            register_camera_shake(app);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The HUD's bike and rider status through the real glue (decided in
    /// chat 2026-12-21): a ride on the in-memory server, the settings and
    /// console commands as the menu sends them, the shared view filler and
    /// the shared HUD widget.
    mod hud_status {
        use std::time::Duration;

        use bevy::time::TimeUpdateStrategy;
        use ocw_client::client::ClientCore;
        use ocw_render::RideView;
        use ocw_render::console::{ConsoleCorePlugin, ConsoleState};
        use ocw_render::damage_hud::{DamageHudPlugin, DamageWidget, spawn_widget};
        use ocw_server::local::FrameServer;
        use ocw_world::Route;

        use super::*;

        #[derive(Resource)]
        struct Ride {
            client: ClientCore,
            server: FrameServer,
        }

        fn step_ride(time: Res<Time>, mut ride: ResMut<Ride>) {
            let now = time.elapsed_secs_f64();
            let Ride { client, server } = &mut *ride;
            server.advance(time.delta_secs_f64());
            for m in server.drain() {
                let _ = client.on_server_message(&m, now);
            }
            client.predict_step();
        }

        /// Both apps' view writer: the ride view from the client.
        fn fill_view(time: Res<Time>, ride: Res<Ride>, mut view: ResMut<RideView>) {
            let now = time.elapsed_secs_f64();
            ocw_client::view::fill(
                &mut view,
                &ride.client,
                now,
                now,
                0.0,
                ocw_client::view::Notices {
                    link: None,
                    loading: None,
                },
                false,
            );
        }

        /// A ride with three bots (to crash into) at 50 frames a second,
        /// joined and past the joining rider's ghost time.
        fn app() -> App {
            let route = Route::test_loop();
            let core = ClientCore::new(route.clone(), "Ada Rider", Default::default());
            let mut server = FrameServer::new(route.clone(), 3, 0.0);
            server.send(&core.hello());
            let mut app = App::new();
            app.add_plugins((MinimalPlugins, ConsoleCorePlugin))
                .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
                    20,
                )))
                .insert_resource(RideView::new(route))
                // The details widget opens with the HUD details (H1); the
                // status line's two damage icons follow `RideView::damage`.
                .insert_resource(ocw_render::hud::HudDetails(true))
                .insert_resource(Ride {
                    client: core,
                    server,
                })
                .insert_resource(crate::RideAccess {
                    client: |w| w.get_resource::<Ride>().map(|r| &r.client),
                    client_mut: |w| {
                        w.get_resource_mut::<Ride>()
                            .map(|r| r.map_unchanged(|r| &mut r.client))
                    },
                    send: |w, bytes| {
                        if let Some(mut r) = w.get_resource_mut::<Ride>() {
                            r.server.send(&bytes);
                        }
                    },
                })
                .add_systems(
                    Update,
                    (step_ride, fill_view).chain().in_set(crate::RideViewSet),
                )
                .add_plugins((
                    crate::settings::SettingsPlugin,
                    CollisionsPlugin,
                    DamageHudPlugin,
                ))
                .add_systems(Startup, |mut commands: Commands| {
                    commands.spawn(Node::default()).with_children(spawn_widget);
                });
            app.world_mut().resource_mut::<ConsoleState>().permission = Permission::Dev;
            for _ in 0..200 {
                app.update();
                if app.world().resource::<Ride>().client.rider_id().is_some() {
                    break;
                }
            }
            assert!(
                app.world().resource::<Ride>().client.rider_id().is_some(),
                "joined"
            );
            run(&mut app, 3.0);
            app
        }

        fn run(app: &mut App, seconds: f64) {
            for _ in 0..(seconds * 50.0) as usize {
                app.update();
            }
        }

        fn command(app: &mut App, line: &str) {
            app.world_mut().resource_mut::<ConsoleState>().queue(line);
            app.update();
        }

        fn shown(app: &mut App) -> bool {
            let w = app.world_mut();
            let node = w
                .query_filtered::<&Node, With<DamageWidget>>()
                .single(w)
                .unwrap();
            let widget = node.display == Display::Flex;
            let icons = w.resource::<RideView>().damage.is_some();
            assert_eq!(widget, icons, "the widget follows the status line's icons");
            widget
        }

        /// Every text of the widget as drawn (texts and spans).
        fn drawn(app: &mut App) -> String {
            let w = app.world_mut();
            let mut out: Vec<String> = w.query::<&Text>().iter(w).map(|t| t.0.clone()).collect();
            out.extend(w.query::<&TextSpan>().iter(w).map(|t| t.0.clone()));
            out.join("|")
        }

        fn status(app: &App) -> ocw_render::damage_hud::DamageWidgetView {
            app.world()
                .resource::<RideView>()
                .damage
                .clone()
                .expect("the status shows")
        }

        /// The status shows exactly while damage can happen: `ride.damage`
        /// on (the setting, as the menu sets it) with collisions on; off
        /// with `ride.damage` off, and off with collisions off even while
        /// `ride.damage` stays on.
        #[test]
        fn the_status_shows_while_collisions_and_damage_are_on() {
            let mut app = app();
            assert!(!shown(&mut app), "damage off by default (Q1)");
            command(&mut app, "set ride.damage on");
            run(&mut app, 1.0);
            assert!(shown(&mut app), "damage on, collisions on");
            let text = drawn(&mut app);
            assert!(
                text.contains("Rider 100 %") && text.contains("Bike 100 %"),
                "{text}"
            );
            assert!(
                text.contains(" Wheels ok") && text.contains(" Frame ok"),
                "{text}"
            );
            command(&mut app, "ride.collisions off");
            run(&mut app, 1.0);
            assert!(!shown(&mut app), "no damage can happen without collisions");
            command(&mut app, "ride.collisions on");
            run(&mut app, 1.0);
            assert!(shown(&mut app), "back with collisions");
            command(&mut app, "set ride.damage off");
            run(&mut app, 1.0);
            assert!(!shown(&mut app), "damage off");
        }

        /// A crash into a bot (the server's collision model, `dev.crash`)
        /// damages the bike and hurts the rider: the status changes with
        /// the hit's highlight; staged part damage and an injury show their
        /// words and effects.
        #[test]
        fn a_collision_and_an_injury_update_the_status() {
            let mut app = app();
            command(&mut app, "set ride.damage on");
            run(&mut app, 1.0);
            let before = status(&app);
            assert_eq!((before.rider.pct, before.bike.pct), (100, 100));
            command(&mut app, "dev.crash");
            // The hit arrives with the next snapshot: highlighted.
            let mut flashed = false;
            for _ in 0..50 {
                app.update();
                let s = status(&app);
                if s.bike.pct < 100 && (s.bike.flash > 0.0 || s.rider.flash > 0.0) {
                    flashed = true;
                    assert!(s.loss.is_some(), "the loss shows: {s:?}");
                    break;
                }
            }
            assert!(
                flashed,
                "the crash took off and flashed: {:?}",
                status(&app)
            );
            let s = status(&app);
            assert!(s.rider.pct < 100 && s.bike.pct < 100, "{s:?}");
            assert!(
                s.groups.iter().any(|g| g.word != "ok"),
                "a part group shows the hit: {:?}",
                s.groups
            );
            // The parts: a buckled rear wheel and a puncture.
            command(&mut app, "dev.damage rear_wheel 40");
            command(&mut app, "dev.damage puncture_front");
            run(&mut app, 1.0);
            let s = status(&app);
            let wheels = s.groups.iter().find(|g| g.name == "Wheels").unwrap();
            assert_eq!(wheels.word, "damaged");
            assert!(
                wheels.status >= ocw_sim::damage::Status::Warning,
                "{wheels:?}"
            );
            let tyres = s.groups.iter().find(|g| g.name == "Tyres").unwrap();
            assert_eq!(tyres.word, "flat");
            let text = drawn(&mut app);
            assert!(
                text.contains("rear wheel buckled: +25 % rolling resistance"),
                "{text}"
            );
            assert!(text.contains("front puncture: max 15 km/h"), "{text}");
            assert!(text.contains(" Tyres flat"), "{text}");
            // The rider: hurt, with the effect.
            command(&mut app, "dev.damage rider 50");
            run(&mut app, 1.0);
            let s = status(&app);
            assert_eq!(s.rider.word, "hurt");
            let text = drawn(&mut app);
            assert!(text.contains("▲ hurt · −6 % power"), "{text}");
        }
    }

    #[test]
    fn only_changed_rules_are_sent_to_a_new_session() {
        assert_eq!(CollisionSettings::default().rules_message(), None);
        let off = CollisionSettings {
            collisions: false,
            ..Default::default()
        };
        assert!(off.rules_message().is_some());
        let aid = CollisionSettings {
            proximity_cue: true,
            ..Default::default()
        };
        assert_eq!(aid.rules_message(), None, "a client-side aid");
        assert_eq!(
            CollisionSettings::default().damage_message(),
            None,
            "Q1: off"
        );
        let damage = CollisionSettings {
            damage: true,
            ..Default::default()
        };
        assert!(damage.damage_message().is_some());
    }
}
