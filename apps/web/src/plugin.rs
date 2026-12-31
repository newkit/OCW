//! Bevy glue of the browser app (spec §14 Phase 10, B1 / B3 / B4): moves
//! the frame time into the [`WebSession`] (the local server or the remote
//! link, the devices and the virtual trainer), runs the client prediction
//! at 50 Hz in `FixedUpdate`, reads the keys, hands the devices the page
//! connected to the session and writes the [`RideView`] the shared
//! renderer (`ocw-render`) draws.

use bevy::prelude::*;
use clap::{Arg, ArgAction, Command, value_parser};
use ocw_client::client::Notice;
use ocw_client::input::{KeyThrottle, LINE_KEY_RATE_MPS, ThrottleKeys, lean_ramp, steer_direction};
use ocw_protocol::v1::{self, client_message::Msg as C};
use ocw_protocol::{client_message, encode};
use ocw_render::RideView;
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, ConsoleState, Permission};
use ocw_render::menu::ride_input;
use ocw_sky::Zone;

use crate::devices::Bluetooth;
use crate::session::{SessionConfig, Transport, WebSession};

/// The ride session (server, client, trainer) as a Bevy resource.
#[derive(Resource)]
pub struct Session(pub WebSession);

/// The ride is ready (a world package: once its first tiles are there);
/// the zone of its place (the shared time machine resolves its own,
/// `ocw_ui::timemachine::WorldPlace`).
#[derive(Resource)]
pub struct Place(pub Zone);

/// The rides this page started after its first (*Where I am* starts one
/// in the page).
#[derive(Resource, Default)]
pub struct RideCount(pub u64);

/// Makes the transport to a remote server (`?server=`, B3): the browser's
/// WebTransport (`crate::browser`), a fake in the tests. Without it a
/// remote config rides on the local server.
#[derive(Resource)]
pub struct MakeTransport(pub TransportFactory);

/// Makes a transport for a remote server's options (shared with the
/// session: a rejoin opens new ones, spec 6.2 *Rejoin*).
pub type TransportFactory = crate::session::MakeLink;

impl MakeTransport {
    /// The transport for the config's server, if it has one.
    pub fn for_config(world: &World, config: &SessionConfig) -> Option<Box<dyn Transport>> {
        let remote = config.remote.as_ref()?;
        let make = world.get_resource::<MakeTransport>()?;
        Some((make.0)(remote))
    }
}

/// The link's numbers as JSON for the page (`window.ocw.netStats()`).
static NET_STATS: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// The last published connection numbers (JSON; empty before the ride).
pub fn net_stats_json() -> String {
    NET_STATS.lock().expect("not poisoned").clone()
}

/// `window.ocw.frames()` (spec 11.4.2 S5): the frame-time recorder's
/// summary and last frames, renewed once a second while the page asks
/// (the summary sorts the frames: not every frame, not unasked).
static FRAMES: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
/// When the page last asked (ms since the page's start; 0: never).
static FRAMES_ASKED_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Frames given to the page.
pub const PAGE_FRAMES: usize = 600;

/// The last published frame record (JSON; `{}` before the first) – and
/// the request for a fresh one within a second.
pub fn frames_json() -> String {
    let now = web_time::Instant::now();
    FRAMES_ASKED_MS.store(page_ms(now).max(1), std::sync::atomic::Ordering::Relaxed);
    let f = FRAMES.lock().expect("not poisoned");
    if f.is_empty() { "{}".into() } else { f.clone() }
}

fn page_ms(now: web_time::Instant) -> u64 {
    static START: std::sync::OnceLock<web_time::Instant> = std::sync::OnceLock::new();
    now.duration_since(*START.get_or_init(|| now)).as_millis() as u64
}

/// Renews `window.ocw.frames()`'s record once a second for 10 s after the
/// page asked (and once before it ever asks: the first answer is not
/// empty after a few seconds).
fn publish_frames(world: &mut World, mut next: Local<f64>) {
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    if now < *next {
        return;
    }
    *next = now + 1.0;
    let asked = FRAMES_ASKED_MS.load(std::sync::atomic::Ordering::Relaxed);
    let recent = asked > 0 && page_ms(web_time::Instant::now()).saturating_sub(asked) < 10_000;
    let never = FRAMES.lock().expect("not poisoned").is_empty() && now > 3.0;
    if !(recent || never) {
        return;
    }
    let json = ocw_ui::perf::frames_page_json(world, PAGE_FRAMES).to_string();
    *FRAMES.lock().expect("not poisoned") = json;
}

/// The page's memory for the recorder: the wasm module's (MB); VRAM is
/// not known in a browser.
fn page_memory() -> (Option<f64>, Option<f64>) {
    (
        crate::wasm_memory_bytes().map(|b| b as f64 / (1024.0 * 1024.0)),
        None,
    )
}

/// *Save performance report* in the browser: a download.
fn page_save(name: &str, bytes: &[u8]) -> Result<String, String> {
    #[cfg(target_arch = "wasm32")]
    {
        crate::browser::download(name, "application/json", bytes);
        Ok(format!("{name} (downloaded)"))
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = bytes;
        Err(format!("{name}: no downloads natively"))
    }
}

pub struct WebSessionPlugin {
    pub config: SessionConfig,
}

impl Plugin for WebSessionPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(crate::here::PageRide::local(self.config.clone()))
            .init_resource::<RideCount>()
            .add_plugins(crate::here::WebHerePlugin)
            .add_plugins(crate::look_around::WebLookAroundPlugin);
        match &self.config.world {
            // A world package (B2): the session starts when its first
            // tiles are there (`crate::world`).
            Some(options) => {
                app.add_plugins(crate::world::WebWorldPlugin {
                    options: options.clone(),
                    session: self.config.clone(),
                });
            }
            None => {
                // (A ride there may come: *Where I am*, spec 3.2.9.)
                crate::world::add_systems(app);
                let (zone, _) = ocw_client::sky::place_zone(None, None);
                let transport = MakeTransport::for_config(app.world(), &self.config);
                if let Some(r) = &self.config.remote {
                    if transport.is_some() {
                        info!(url = %r.url, "connecting to the remote server (WebTransport)");
                    } else {
                        warn!(url = %r.url, "no WebTransport here: riding on the local server");
                    }
                }
                app.insert_resource(Session(WebSession::new(self.config.clone(), transport)))
                    .insert_resource(Place(zone));
            }
        }
        // Dev commands (teleport …) only on the local server; a remote
        // server refuses them anyway.
        if self.config.remote.is_none() {
            app.add_systems(Startup, enable_dev_commands);
        } else {
            app.add_systems(Update, dev_from_server);
        }
        // The shared UI (spec §14 Phase 10, B6: the desktop's menus, time
        // and weather machines, events, collisions) reaches the session's
        // client through this.
        app.insert_resource(ocw_ui::RideAccess {
            client: |w| w.get_resource::<Session>().map(|s| &s.0.client),
            client_mut: |w| {
                w.get_resource_mut::<Session>()
                    .map(|s| s.map_unchanged(|s| &mut s.0.client))
            },
            send: |w, bytes| {
                if let Some(mut s) = w.get_resource_mut::<Session>() {
                    s.0.send(&bytes);
                }
            },
        })
        .insert_resource(ocw_ui::UiPlatform(ocw_ui::Platform::Browser))
        // The workshop, the character and the garage (spec 14 Phase 4, 4O
        // part 3): the desktop's, on the signed-in rider's account; locked
        // for anonymous riders (Phase 10 Q5).
        .add_plugins(crate::workshop::WebWorkshopPlugin {
            local: self.config.remote.is_none(),
            local_wallet: false,
        })
        .configure_sets(Update, ViewUpdated.in_set(ocw_ui::RideViewSet));
        // The start cover (3.2 *Start*): the loading screen stays and the
        // virtual trainer holds until the frames have settled.
        if !app.is_plugin_added::<ocw_ui::start_cover::StartCoverPlugin>() {
            app.add_plugins(ocw_ui::start_cover::StartCoverPlugin);
        }
        app.add_systems(PreUpdate, cover_ride.before(frame));
        // The one loading screen from the page's start to the ride, on the
        // cover (10G *One loading screen*).
        if !app.is_plugin_added::<crate::loading::LoadingPlugin>() {
            app.add_plugins(crate::loading::LoadingPlugin);
        }
        // The network overlay's numbers and the catch-up after a long
        // frame (spec 6.2.1 N12; shared with the desktop).
        if !app.is_plugin_added::<ocw_ui::net::NetPlugin>() {
            app.add_plugins(ocw_ui::net::NetPlugin);
        }
        // The frame-time recorder, `perf`, the performance graph (spec
        // 11.4.2 S5; shared with the desktop): the page's memory, a report
        // as a download, `window.ocw.frames()`.
        if !app.is_plugin_added::<ocw_ui::perf::PerfPlugin>() {
            app.add_plugins(ocw_ui::perf::PerfPlugin);
        }
        app.insert_resource(ocw_ui::perf::PerfHost {
            memory: page_memory,
            save: page_save,
        })
        .insert_resource(ocw_ui::perf::PerfContext {
            app: None,
            build: crate::build_id(),
        })
        .add_systems(Last, publish_frames.after(ocw_ui::perf::PerfSet));
        app.add_systems(PreUpdate, clock_catch_up.before(ocw_ui::net::CatchUpSet));
        app.add_systems(
            PreUpdate,
            (arm_rejoin, crate::heap::open, frame, || {
                crate::heap::close("session: frame")
            })
                .chain()
                .after(ocw_ui::net::CatchUpSet)
                .run_if(riding),
        )
        .add_systems(Last, (flush, publish_stats).run_if(riding))
        .add_systems(
            FixedUpdate,
            (crate::heap::open, predict, || {
                crate::heap::close("session: predict")
            })
                .chain()
                .run_if(resource_exists::<Session>),
        )
        .add_systems(
            Update,
            // Unicorn mode (spec §14 Phase 13B): in flight only the
            // rider's own pair of power keys counts, as on the desktop.
            (
                keys.run_if(ride_input),
                send_steer,
                crate::heap::open,
                update_view,
                || crate::heap::close("session: view"),
            )
                .chain()
                .in_set(ViewUpdated)
                .run_if(riding),
        )
        .add_systems(Update, crate::console_from_page)
        .add_systems(Update, devices.after(update_view).run_if(riding));
        #[cfg(target_arch = "wasm32")]
        app.add_systems(Startup, crate::browser_devices::start);
        register_commands(app);
        // ANT+ over WebUSB (spec 14 Phase 17 A5): the stick, the key, the
        // search.
        crate::ant::register(app);
    }
}

/// The frame's ride view is written (the audio and voice systems run
/// after it).
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct ViewUpdated;

/// A ride is running (with a world package only once it is loaded).
fn riding(session: Option<Res<Session>>, place: Option<Res<Place>>) -> bool {
    session.is_some() && place.is_some()
}

/// The start cover's side of the ride: ready once the rider joined (the
/// world loaded), and the virtual trainer holds 0 W while it covers.
fn cover_ride(
    session: Option<ResMut<Session>>,
    place: Option<Res<Place>>,
    cover: Option<Res<ocw_ui::start_cover::StartCover>>,
    ground: Option<Res<ocw_render::package::GroundMissing>>,
    mut ready: ResMut<ocw_ui::start_cover::RideReady>,
) {
    // Ready once the rider is in (joined) and the ground around it is
    // drawn (its tiles are built between the frames): the meshes come in
    // under the cover, their pipelines compile there.
    let riding = place.is_some()
        && !ground.is_some_and(|g| g.0)
        && session
            .as_ref()
            .is_some_and(|s| s.0.client.rider_id().is_some());
    if ready.0 != riding {
        ready.0 = riding;
    }
    if let Some(mut s) = session {
        let hold =
            cover.is_some_and(|c| c.cover == ocw_ui::start_cover::CoverFor::Ride && c.covered());
        if s.0.hold_trainer != hold {
            s.0.hold_trainer = hold;
        }
    }
}

/// The local server allows dev commands (teleport …), as on the desktop.
fn enable_dev_commands(mut console: ResMut<ConsoleState>) {
    console.permission = Permission::Dev;
}

/// A remote server that accepts dev commands (`ocw-server --dev-commands`,
/// for tests; its welcome says so) allows them too.
fn dev_from_server(session: Option<Res<Session>>, console: Option<ResMut<ConsoleState>>) {
    let Some(mut console) = console else {
        return;
    };
    if session.is_some_and(|s| s.0.client.dev_commands_allowed())
        && console.permission < Permission::Dev
    {
        console.permission = Permission::Dev;
    }
}

/// Gives a remote session what its rejoin needs (spec 6.2 *Rejoin*): the
/// transport maker and, in the browser, the join info fetch.
fn arm_rejoin(mut session: ResMut<Session>, make: Option<Res<MakeTransport>>) {
    let s = &mut session.0;
    if !s.is_remote() || s.rejoin.make.is_some() {
        return;
    }
    let Some(make) = make else {
        return;
    };
    s.rejoin.make = Some(make.0.clone());
    #[cfg(target_arch = "wasm32")]
    {
        s.rejoin.fetch = Some(std::sync::Arc::new(|url: &str, slot| {
            let url = url.to_owned();
            wasm_bindgen_futures::spawn_local(async move {
                let got = crate::browser::fetch_text(&url).await;
                *slot.lock().expect("not poisoned") = Some(got);
            });
        }));
    }
}

/// The frame's time into the session; the server's notices to the console.
fn frame(
    time: Res<Time>,
    fixed: Res<Time<Fixed>>,
    mut session: ResMut<Session>,
    mut console: ResMut<ConsoleState>,
    grants: Option<ResMut<crate::voice::PendingVoiceGrants>>,
    mut reports: ResMut<crate::reports::Reports>,
    mut commands: Commands,
) {
    let now = time.elapsed_secs_f64();
    let remote = session.0.is_remote();
    // The last prediction step's time: the worker's stamps count the steps
    // taken since a snapshot came (10G *B3 worker*).
    session.0.step_s = Some(fixed.elapsed_secs_f64());
    let notices = session.0.frame(time.delta_secs_f64(), now);
    // The voice token grants (spec §7) go to the voice controller.
    if let Some(mut g) = grants {
        g.collect(&notices);
    }
    for notice in notices {
        match notice {
            Notice::Joined { rider_id, route_id } => {
                let at = if remote { "remote" } else { "local" };
                info!(rider = %rider_id, route = %route_id, "joined the {at} server");
                // The server replaced the name (spec §14 Phase 4, 4N N1).
                if let Some(note) = session.0.client.name_note() {
                    console.print(note.to_string());
                }
                // Another physics model on the server (spec 5.1).
                if let Some(note) = session.0.client.physics_note() {
                    warn!("{note}");
                    console.print(note);
                }
                // Another version of the session's grid world (spec 4.7.4 S-3c).
                if let Some(note) = session.0.client.world_version_note() {
                    console.print(note);
                }
            }
            Notice::Rejected(reason) => {
                error!(%reason, "server rejected us");
                console.print(format!("game server: refused: {reason}"));
            }
            Notice::CommandResult(text) => {
                // The rejoin's lines also go to the page's log (the
                // browser tests read them; spec 6.2 *Rejoin*).
                if text.starts_with("game server: ") {
                    info!("{text}");
                }
                console.print(text)
            }
            Notice::WorldRefused(why) => {
                console.print(format!("error: {why}"));
                commands.queue(move |w: &mut World| ocw_ui::world_list::say_refused(w, &why));
            }
            Notice::God { message, .. } => console.print(message),
            // The browser has no Restart (a page reload starts again).
            Notice::Voice(_) | Notice::WorldChange(_) | Notice::Restarted => {}
        }
    }
    let count = match session.0.remote_link() {
        Some(r) => r.timing.snapshots(),
        None => session.0.ticks,
    };
    if reports.ticks(now, count) {
        let s = &session.0;
        let state = s.client.state();
        if let Some(r) = s.remote_link() {
            let t = r.timing.summary();
            let status = s.link_notice().unwrap_or_else(|| "connected".into());
            info!(
                snapshots = t.snapshots,
                others = r.others_seen.len(),
                acked_seq = r.acked_seq,
                distance_m = format!("{:.1}", state.distance),
                speed_kmh = format!("{:.1}", ocw_core::mps_to_kmh(state.speed)),
                power_w = s.ridden_power_w(),
                jitter_ms = format!("{:.1}", t.jitter_ms),
                %status,
                "remote server running"
            );
            return;
        }
        info!(
            ticks = s.ticks,
            distance_m = format!("{:.1}", state.distance),
            speed_kmh = format!("{:.1}", ocw_core::mps_to_kmh(state.speed)),
            power_w = s.ridden_power_w(),
            held = s.hold_trainer,
            "local server running"
        );
    }
}

/// Sends what the frame's systems queued for a remote server (steering,
/// commands) without waiting for the next frame.
fn flush(time: Res<Time>, mut session: ResMut<Session>) {
    session.0.flush(time.elapsed_secs_f64());
}

/// Publishes the link's numbers for `window.ocw.netStats()` (twice a
/// second).
fn publish_stats(time: Res<Time>, session: Res<Session>, mut next: Local<f64>) {
    let now = time.elapsed_secs_f64();
    if now < *next {
        return;
    }
    *next = now + 0.5;
    *NET_STATS.lock().expect("not poisoned") = session.0.stats_json();
}

/// A long frame's dropped time is caught up by the prediction on a remote
/// server (its own clock), never on the local one, which the same frames
/// step (spec 6.2.1 N12: the snap at the page's start).
fn clock_catch_up(session: Option<Res<Session>>, mut catch_up: ResMut<ocw_ui::net::ClockCatchUp>) {
    let remote = session.is_some_and(|s| s.0.is_remote());
    if catch_up.0 != remote {
        catch_up.0 = remote;
    }
}

/// Client-side prediction of the own rider at the server's tick rate.
fn predict(mut session: ResMut<Session>) {
    session.0.client.predict_step();
}

/// The desktop's ride keys and gamepad (spec 3.2.2; the pads through the
/// browser's Gamepad API, B6): ↑ / D-pad up / the right trigger add
/// power, ↓ / the left stick down / the left trigger stop, A / South
/// autodrive (South closes an event's results first), W / West wild mode,
/// ← / → and the left stick the line (autodrive) or the lean; in a free
/// ride Delete / Q and Page Down / E (D-pad left / right) the junction's
/// exit, U the U-turn, J back to the route (spec 3.2.5).
/// The keys and buttons are the bindings' (spec §3.2.1 M9, shared with the
/// desktop: `ocw_ui::bindings`).
#[allow(clippy::too_many_arguments)] // a Bevy system: one parameter per resource
fn keys(
    keys: Res<ButtonInput<KeyCode>>,
    pads: Query<(Entity, &Gamepad)>,
    time: Res<Time>,
    mut session: ResMut<Session>,
    mut throttle: Local<KeyThrottle>,
    mut upright_pause: Local<f64>,
    mut ride_pads: Local<ocw_ui::controls::RidePads>,
    mut stick_was_used: Local<bool>,
    bindings: Option<Res<ocw_ui::bindings::ActiveBindings>>,
    touch_power: Option<ResMut<ocw_ui::touch::TouchPower>>,
) {
    use ocw_client::bindings::Action;
    let default = ocw_ui::bindings::ActiveBindings::default();
    let b = bindings.as_deref().unwrap_or(&default);
    let s = &mut session.0;
    let dt = time.delta_secs_f64();
    let now = time.elapsed_secs_f64();
    let pad = ride_pads.read_bound(pads.iter(), b);
    let pressed = |a| b.just_pressed(a, &keys, pads.iter().map(|(_, p)| p));
    let mut power_keys: ThrottleKeys = ocw_ui::controls::throttle_keys(b, &keys, &pad);
    // The touch zones (spec 3.2.3: the top of the screen is faster, the
    // bottom slower): a phone has no ↑ / ↓.
    if let Some(mut t) = touch_power {
        power_keys = power_keys.or(t.take());
    }
    if s.client.god().active() {
        // The arrows, the pads and the screen are the flight's; the
        // rider's watts have their own pair of keys (spec 3.2 *The rider's
        // watts in flight*).
        let rider = ocw_ui::power_keys::flight_throttle_keys(b, &keys, pads.iter().map(|(_, p)| p));
        s.throttle_in_flight(&mut throttle, rider, dt, now);
        return;
    }
    s.throttle(&mut throttle, power_keys, dt, now);
    // An event's results panel takes A / South first (spec §2.3), as on
    // the desktop.
    let autodrive = pressed(Action::Autodrive);
    if autodrive && s.client.results_input(now) {
        s.client.dismiss_results(now);
    } else if autodrive {
        let on = !s.client.autodrive();
        s.client.set_autodrive(on);
        info!("autodrive {}", if on { "on" } else { "off" });
    }
    // Free ride: U-turn, rejoin, the junction exits (shared with the
    // desktop; ← / → never choose the exit, spec 3.2.5).
    let (msgs, said) =
        ocw_ui::controls::free_ride_keys(b, &keys, pads.iter().map(|(_, p)| p), &mut s.client, now);
    for line in said {
        info!("{line}");
    }
    for msg in msgs {
        s.send(&msg);
    }
    if pressed(Action::Wild) {
        let wild = !s.client.wild();
        s.client.set_wild(wild);
        info!("wild mode {}", if wild { "on" } else { "off" });
    }
    let dir = steer_direction(
        b.pressed(Action::SteerLeft, &keys, pads.iter().map(|(_, p)| p)),
        b.pressed(Action::SteerRight, &keys, pads.iter().map(|(_, p)| p)),
    );
    let stick_active = pad.stick_x.abs() >= ocw_client::input::STICK_DEAD_ZONE;
    // Which input steers, for the steering debug log (spec 5.2.1).
    if stick_active {
        s.client
            .note_steer_input(ocw_client::steering_log::SteerSource::Pad);
    } else if dir != 0.0 {
        s.client
            .note_steer_input(ocw_client::steering_log::SteerSource::Keys);
    }
    if s.client.autodrive() {
        let shift = dir
            + if stick_active {
                f64::from(pad.stick_x)
            } else {
                0.0
            };
        if shift != 0.0 {
            s.client.steer_by(shift * LINE_KEY_RATE_MPS * dt);
        }
        *stick_was_used = false;
        return;
    }
    if stick_active || *stick_was_used {
        // The stick sets the lean directly; back to centre = upright.
        s.client
            .set_lean(ocw_client::input::stick_lean(pad.stick_x));
        *stick_was_used = stick_active;
        return;
    }
    let lean = s.client.lean().unwrap_or(0.0);
    let next = lean_ramp(lean, dir, &mut upright_pause, dt);
    if dir != 0.0 && next != lean {
        s.client.set_lean(next);
    }
}

/// Sends the steering intent when it changed.
fn send_steer(time: Res<Time>, mut session: ResMut<Session>) {
    let s = &mut session.0;
    // A steering plate's angle as the lean (spec 3.4.3).
    if let Some(line) = s.client.apply_steering_device(time.elapsed_secs_f64()) {
        info!("{line}");
    }
    if let Some(msg) = s.client.steer_message(time.elapsed_secs_f64()) {
        s.send(&msg);
    }
    if let Some(msg) = s.client.turn_message() {
        s.send(&msg);
    }
    // A sample when none went for 100 ms (spec 6.2.1 O1).
    if let Some(msg) = s.client.heartbeat() {
        s.send(&msg);
    }
}

/// The ride for the renderer: the same view as the desktop's
/// (`ocw_client::view::fill`: riders interpolated between the 50 Hz
/// prediction steps, the event, the notices, the riding aids, the damage
/// widget) and the status line; the sky and the weather come from the
/// shared time and weather machines (`ocw_ui`).
fn update_view(
    time: Res<Time>,
    fixed: Res<Time<Fixed>>,
    mut session: ResMut<Session>,
    shake: Option<Res<ocw_ui::collisions::CameraShake>>,
    access: Option<Res<ocw_render::access::Accessibility>>,
    stream: Option<Res<crate::world::WorldStream>>,
    mut view: ResMut<RideView>,
) {
    let now = time.elapsed_secs_f64();
    let s = &mut session.0;
    let link = s.link_notice();
    ocw_client::view::fill(
        &mut view,
        &s.client,
        now,
        now,
        fixed.overstep_fraction_f64(),
        ocw_client::view::Notices {
            link: link.as_deref(),
            loading: None,
        },
        // Reduced motion (spec §3.2.1 M9): no shake.
        shake.is_none_or(|s| s.0) && !access.is_some_and(|a| a.reduced_motion),
    );
    view.status = s.status_line();
    // A lean grid ride's resident road blocks (spec 4.7.5 E2): a debug
    // line with the HUD details (3.2 H2).
    view.road_blocks = stream.as_ref().and_then(|w| w.blocks_line());
    view.status_compact = Some(s.status_compact());
    // How smoothly the riders move (remote rides; `net.stats`).
    s.observe_motion(now, fixed.overstep_fraction_f64());
}

/// The devices (B4): the ones the page connected start in the session;
/// connects, drops and workout steps to the console; the workout panel;
/// the devices' JSON for the page's overlay (twice a second); the shared
/// Settings → Devices page.
#[allow(clippy::too_many_arguments)]
fn devices(
    time: Res<Time>,
    mut session: ResMut<Session>,
    mut console: ResMut<ConsoleState>,
    mut view: ResMut<RideView>,
    menu: Option<ResMut<ocw_ui::menu::DevicesMenu>>,
    key: Option<Res<ocw_ui::key_entry::KeyEntry>>,
    mut said: Local<bool>,
    mut next: Local<f64>,
    mut loaded: Local<bool>,
) {
    let s = &mut session.0;
    #[cfg(target_arch = "wasm32")]
    {
        if !*loaded {
            // The first frame of the ride: this origin's devices.
            s.devices.remembered = crate::browser_devices::load_remembered();
            s.devices.hr = crate::browser_devices::load_hr();
        }
        s.devices.bluetooth = crate::browser_devices::bluetooth();
        for line in crate::browser_devices::hand_over(&mut s.devices) {
            info!("{line}");
            console.print(line);
        }
        // The sensor bridge (spec 14 Phase 10, 10D.2): the page's code
        // (`?bridge=`, or this origin's last one) at the first frame.
        if !*loaded {
            let _ = crate::bridge::supported();
            if let Some(code) = crate::bridge::page_code() {
                crate::bridge::request(code);
            }
        }
    }
    if let Some(code) = crate::bridge::take_request() {
        let line = use_bridge(s, &code).unwrap_or_else(|e| format!("bridge: {e}"));
        info!("{line}");
        console.print(line);
    }
    s.devices.bridge_info = crate::bridge::info();
    // ANT+ over WebUSB: the search, the page's lines, the menu's info; the
    // remembered ANT+ sensors at the first frame.
    let typing = key.filter(|k| k.typing).map(|k| k.shown(16));
    crate::ant::frame(&mut s.devices, time.elapsed_secs_f64(), !*loaded, typing);
    // Remembered once connected (spec §3.2.1 *Devices*): saved then.
    if std::mem::take(&mut s.devices.remembered_changed) {
        persist(s);
    }
    // The paired heart-rate sensor (spec 3.4.2): saved when it changes.
    if std::mem::take(&mut s.devices.hr_changed) {
        persist_hr(s);
    }
    if let Some(mut menu) = menu {
        let mut info = s.devices.menu_info();
        // Settings → Devices → Trainer: the power now.
        info.power_w = ocw_client::menu::devices::power_now(&view);
        if menu.0 != info {
            menu.0 = info;
        }
    }
    *loaded = true;
    if !*said && s.devices.bluetooth != Bluetooth::Unknown {
        *said = true;
        match s.devices.bluetooth {
            Bluetooth::Missing => console.print(crate::devices::NO_WEB_BLUETOOTH),
            Bluetooth::NoAdapter => console.print(crate::devices::NO_ADAPTER),
            _ => {}
        }
    }
    for line in s.devices.take_messages() {
        info!("{line}");
        console.print(line);
    }
    let panel = s.devices.workout.panel(s.devices.ftp_w);
    if view.workout != panel {
        view.workout = panel;
    }
    let now = time.elapsed_secs_f64();
    if now >= *next {
        *next = now + 0.5;
        let json = devices_json(s);
        #[cfg(target_arch = "wasm32")]
        crate::browser_devices::publish(json);
        #[cfg(not(target_arch = "wasm32"))]
        let _ = json;
    }
}

/// The devices' JSON with the rider's power (the page's overlay and the
/// browser test).
pub fn devices_json(s: &WebSession) -> String {
    let mut v = s.devices.json(s.power_w());
    v["rider_power_w"] = s.client.power_w().into();
    v["virtual_sample"] = s.client.virtual_power().into();
    v["distance_m"] = s.client.state().distance.into();
    v["joined"] = s.client.rider_id().is_some().into();
    v["bridge"] = crate::bridge::json();
    v["ant"] = crate::ant::json(&s.devices);
    v.to_string()
}

/// Uses the trainer of the desktop app with this code (the sensor bridge,
/// spec 14 Phase 10, 10D.2): a device of the ride, replacing an earlier
/// bridge.
pub fn use_bridge(s: &mut WebSession, typed: &str) -> Result<String, String> {
    let code = ocw_bridge::PairingCode::parse(typed).map_err(|e| e.to_string())?;
    let handle = crate::bridge::start(code)?;
    s.devices.forget(crate::bridge::BRIDGE_ID);
    let line = s.devices.add(
        handle,
        ocw_devices::ble::web::DeviceKind::Trainer,
        crate::bridge::BRIDGE_ID.into(),
    );
    Ok(format!("{line}: code {code}, desktop at {}", code.url()))
}

/// Saves the remembered devices (the page's `localStorage`).
fn persist(s: &WebSession) {
    #[cfg(target_arch = "wasm32")]
    crate::browser_devices::save_remembered(&s.devices.remembered);
    #[cfg(not(target_arch = "wasm32"))]
    let _ = s;
}

/// Saves the paired heart-rate sensor (the page's `localStorage`).
fn persist_hr(s: &WebSession) {
    #[cfg(target_arch = "wasm32")]
    crate::browser_devices::save_hr(&s.devices.hr);
    #[cfg(not(target_arch = "wasm32"))]
    let _ = s;
}

/// `hr.pair <id|bluetooth>` (spec 3.4.2): the browser's chooser for a
/// Bluetooth strap (the key press or tap is its user gesture; the strap
/// chosen becomes the paired one), an ANT+ strap through the page's stick
/// by id, or a running strap by id.
pub fn pair_hr(s: &mut WebSession, which: &str) -> Result<String, String> {
    let running = s.devices.devices.iter().any(|d| d.id == which);
    if running {
        return s.devices.pair_hr(which);
    }
    if ocw_devices::ant::AntDeviceId::is_ant(which) {
        crate::ant::connect(&mut s.devices, which)?;
        return s.devices.pair_hr(which);
    }
    // `bluetooth`, or a remembered strap the browser reaches only through
    // its chooser.
    #[cfg(not(target_arch = "wasm32"))]
    if s.devices.bluetooth == Bluetooth::Missing {
        return Err(crate::devices::NO_WEB_BLUETOOTH.into());
    }
    s.devices.pair_next_strap = true;
    connect_device(ocw_devices::ble::web::DeviceKind::HeartRate).inspect_err(|_| {
        s.devices.pair_next_strap = false;
    })
}

/// Before a streamed world is loaded there is no ride yet.
const NO_RIDE: &str = "no ride yet (the world is still loading)";

fn session_mut(world: &mut World) -> Result<&mut WebSession, String> {
    world
        .get_resource_mut::<Session>()
        .map(|s| &mut s.into_inner().0)
        .ok_or_else(|| NO_RIDE.to_string())
}

/// `devices.connect`: the browser's chooser (Web Bluetooth needs the key
/// press that ran the command: a user gesture).
fn connect_device(kind: ocw_devices::ble::web::DeviceKind) -> Result<String, String> {
    #[cfg(target_arch = "wasm32")]
    return crate::browser_devices::connect(kind);
    #[cfg(not(target_arch = "wasm32"))]
    Err(format!(
        "no Web Bluetooth outside the browser ({})",
        kind.label()
    ))
}

/// `workout list`: the bundled examples (the browser has no workouts
/// folder yet).
fn workout_list() -> String {
    ocw_client::workout::EXAMPLES
        .iter()
        .filter_map(|(file, text)| {
            let w = ocw_sim::workout::Workout::parse_file(file, text).ok()?;
            Some(format!(
                "{} ({}): workout start --example {}",
                w.name,
                ocw_sim::workout::format_duration(w.duration_s()),
                ocw_client::workout::example_name(file)
            ))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// `net check` lines that came since the last frame, to the console.
fn net_check_lines(mut console: ResMut<ConsoleState>) {
    let lines = std::mem::take(&mut *crate::netcheck::LINES.lock().expect("not poisoned"));
    for l in lines {
        console.print(l);
    }
}

/// `net check [URL]` (spec 6.2 *Connection check*): the browser's checks.
fn net_check(world: &mut World, arg: &str) -> Result<String, String> {
    let default = world
        .get_resource::<Session>()
        .and_then(|s| s.0.rejoin.info.as_ref().map(|(u, _)| u.clone()))
        .unwrap_or_else(|| ocw_client::public::PUBLIC_JOIN_INFO.to_owned());
    let url = crate::netcheck::info_url(arg, Some(&default)).ok_or("net check: no server")?;
    #[cfg(target_arch = "wasm32")]
    {
        crate::netcheck::start(url);
        Ok("net check: checking (at most 10 s) …".into())
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        Err(format!("net check {url}: only in the browser"))
    }
}

fn register_commands(app: &mut App) {
    app.add_plugins(crate::reports::ReportsPlugin);
    app.add_systems(Update, net_check_lines);
    app.console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("net.check")
            .about("Check the game and voice servers without joining (join info, WebTransport, voice): HOST or a join info URL; default the public server")
            .arg(Arg::new("host")),
        |world, m| {
            let h = m.get_one::<String>("host").cloned().unwrap_or_default();
            net_check(world, &h)
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("net")
            .about("Network: `net check [HOST]` checks a server without joining")
            .arg(Arg::new("what").required(true).value_parser(["check"]))
            .arg(Arg::new("host")),
        |world, m| {
            let h = m.get_one::<String>("host").cloned().unwrap_or_default();
            net_check(world, &h)
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("net.reconnect")
            .about("The rejoin after a lost connection: status (default), stop (ride on alone, offline) or now (try at once)")
            .arg(Arg::new("what").value_parser(["status", "stop", "now"])),
        |world, m| {
            let what = m.get_one::<String>("what").map_or("status", String::as_str);
            let what = what.to_owned();
            session_mut(world)?.reconnect_command(&what)
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("world.info")
            .about("Show the streamed world: loading, tiles, memory, storage"),
        |world, _| {
            let s = world
                .get_resource::<crate::world::WorldStream>()
                .ok_or("no world package (the page has no ?world=)")?;
            let mut lines = s.screen.clone();
            if let Some(id) = &s.identity {
                lines.insert(0, format!("package {id}"));
            }
            lines.push(s.status_line(crate::wasm_memory_bytes()));
            Ok(lines.join("\n"))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("sim.power")
            .about("Set the virtual trainer's power (W; below 0, to -100: the virtual trainer at 0 W and the keys' part negative - the rider reverses)")
            .arg(
                Arg::new("watts")
                    .required(true)
                    .allow_negative_numbers(true)
                    .value_parser(value_parser!(f64)),
            ),
        |world, m| {
            let w = *m.get_one::<f64>("watts").expect("required");
            let s = session_mut(world)?;
            let set = s.set_power(w);
            // Below 0 W the keys' part makes the total negative (spec 3.2
            // *Negative watts reverse*); at 0 W and more it is 0.
            if let Some(msg) = s.client.override_key_power(w.min(0.0)) {
                s.send(&msg);
            }
            if w < 0.0 {
                return Ok(format!("virtual power 0 W, keys {:.0} W: reverse", s.client.key_power_w()));
            }
            Ok(format!("virtual power {set:.0} W"))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::Dev,
        Command::new("teleport")
            .about("Move the local rider to a distance on the route (km)")
            .arg(
                Arg::new("km")
                    .required(true)
                    .value_parser(value_parser!(f64)),
            ),
        |world, m| {
            let km = *m.get_one::<f64>("km").expect("required");
            let msg = encode(&client_message(C::Dev(v1::DevCommand {
                cmd: Some(v1::dev_command::Cmd::TeleportDistanceM(km * 1000.0)),
            })));
            session_mut(world)?.send(&msg);
            // The server confirms; the prediction snaps on the next snapshot.
            Ok(String::new())
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("devices.list")
            .about("Show Web Bluetooth, the connected and the remembered devices"),
        |world, _| Ok(session_mut(world)?.devices.list()),
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("devices.connect")
            .about("Choose a Bluetooth trainer, power meter or heart-rate strap (trainer, power, hr). Use Devices for Safari setup and trainer control. ANT+ sensors use their ant: id.")
            .arg(Arg::new("kind").required(true)),
        |world, m| {
            let kind = m.get_one::<String>("kind").expect("required");
            if ocw_devices::ant::AntDeviceId::is_ant(kind) {
                return crate::ant::connect(&mut session_mut(world)?.devices, kind);
            }
            let kind = ocw_devices::ble::web::DeviceKind::parse(kind)
                .ok_or_else(|| format!("unknown device kind {kind} (trainer, power, hr, or an ant: id)"))?;
            connect_device(kind)
        },
    ))
    // Settings → Devices → Heart rate (spec 3.4.2).
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("hr.scan")
            .about("Discover heart-rate sensors: the ANT+ search through the page's stick (WebUSB); Bluetooth straps are in the browser's list (hr.pair bluetooth)")
            .arg(
                Arg::new("stop")
                    .long("stop")
                    .action(ArgAction::SetTrue)
                    .help("Stop the search"),
            ),
        |world, m| {
            let now = world.resource::<Time>().elapsed_secs_f64();
            let stop = m.get_flag("stop");
            let s = session_mut(world)?;
            let info = s.devices.menu_info();
            let bluetooth = match &info.hr.bluetooth {
                Some(why) => format!("Bluetooth: {why}"),
                None => "Bluetooth: Choose a Bluetooth strap opens the browser's list".into(),
            };
            match ocw_client::menu::heart_rate::ant_problem(&info) {
                None => crate::ant::scan(&mut s.devices, now, stop).map(|l| format!("{l}; {bluetooth}")),
                Some(r) if !stop => Ok(format!(
                    "{}: {}; {bluetooth}",
                    r.label,
                    r.value.unwrap_or_default()
                )),
                Some(_) => Err("no ANT+ search is running".into()),
            }
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("hr.pair")
            .about("Pair the heart-rate sensor: bluetooth (the browser's list), an ANT+ strap's ant: id, or a connected strap's id; it is kept in this browser and its heart rate is used")
            .arg(Arg::new("sensor").required(true)),
        |world, m| {
            let which = m.get_one::<String>("sensor").expect("required").clone();
            pair_hr(session_mut(world)?, &which)
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("hr.forget").about("Forget the paired heart-rate sensor (it disconnects)"),
        |world, _| {
            let s = session_mut(world)?;
            let line = s.devices.forget_hr()?;
            persist(s);
            Ok(line)
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("hr.reconnect")
            .about("Reconnect the paired heart-rate sensor at the start: on (default) or off")
            .arg(Arg::new("on").required(true).value_parser(["on", "off"])),
        |world, m| {
            let on = m.get_one::<String>("on").expect("required") == "on";
            Ok(session_mut(world)?.devices.set_hr_reconnect(on))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("hr.status").about("The paired heart-rate sensor and where the heart rate comes from"),
        |world, _| {
            use ocw_client::menu::heart_rate as hr;
            let info = session_mut(world)?.devices.menu_info();
            Ok(match hr::paired(&info) {
                Some((_, e)) => format!(
                    "paired: {} ({}), {}; heart rate from: {}",
                    e.name,
                    hr::transport(e),
                    hr::state(e, info.hr.live(&e.id)).text(),
                    info.hr.source.as_deref().unwrap_or("none")
                ),
                None => format!(
                    "no heart-rate sensor paired; heart rate from: {}",
                    info.hr.source.as_deref().unwrap_or("none")
                ),
            })
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("bridge.pair")
            .about("Use the trainer of the desktop app on the same network (the sensor bridge): the code it shows under Settings → Devices → Trainer → Share with a browser; without a code the page asks for it")
            .arg(Arg::new("code").num_args(0..)),
        |world, m| {
            let typed: Vec<String> = m
                .get_many::<String>("code")
                .map(|v| v.cloned().collect())
                .unwrap_or_default();
            let typed = if typed.is_empty() {
                #[cfg(target_arch = "wasm32")]
                let asked = crate::bridge::prompt_code();
                #[cfg(not(target_arch = "wasm32"))]
                let asked: Option<String> = None;
                asked.ok_or("no code typed")?
            } else {
                typed.join("")
            };
            match world.get_resource_mut::<Session>() {
                Some(mut s) => use_bridge(&mut s.0, &typed),
                None => {
                    // The world is still loading: used once the ride runs.
                    ocw_bridge::PairingCode::parse(&typed).map_err(|e| e.to_string())?;
                    crate::bridge::request(typed);
                    Ok("the bridge connects when the ride starts".into())
                }
            }
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("bridge.stop").about("Stop using the desktop app's trainer (the sensor bridge)"),
        |world, _| {
            let s = session_mut(world)?;
            let n = s.devices.forget(crate::bridge::BRIDGE_ID);
            crate::bridge::stopped();
            Ok(if n > 0 {
                "stopped using the desktop app's trainer".into()
            } else {
                "the bridge was not in use".into()
            })
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("bridge.status").about("The sensor bridge: code, state, round trip, readings"),
        |_, _| Ok(crate::bridge::json().to_string()),
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("devices.forget")
            .about("Disconnect and forget a device (name or id), or all")
            .arg(Arg::new("device").required(true)),
        |world, m| {
            let which = m.get_one::<String>("device").expect("required");
            let s = session_mut(world)?;
            match s.devices.forget(which) {
                0 => Err(format!("no device {which}")),
                n => {
                    persist(s);
                    Ok(format!("forgot {n} device(s)"))
                }
            }
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("trainer.mode")
            .about("Trainer control: sim (simulate the road), erg (hold a power), off")
            .arg(
                Arg::new("mode")
                    .required(true)
                    .value_parser(["sim", "erg", "off"]),
            ),
        |world, m| {
            let mode = m.get_one::<String>("mode").expect("required");
            session_mut(world)?.devices.set_mode(mode)
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("trainer.difficulty")
            .about("Trainer difficulty in percent (scales the road gradient in SIM mode)")
            .arg(
                Arg::new("percent")
                    .required(true)
                    .value_parser(value_parser!(f64)),
            ),
        |world, m| {
            let p = *m.get_one::<f64>("percent").expect("required");
            if !(0.0..=100.0).contains(&p) {
                return Err("difficulty must be between 0 and 100 %".into());
            }
            session_mut(world)?
                .devices
                .trainer
                .set_difficulty(p / 100.0);
            Ok(format!("trainer difficulty {p:.0} %"))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("erg.target")
            .about("ERG mode with this target power in watts")
            .arg(
                Arg::new("watts")
                    .required(true)
                    .value_parser(value_parser!(f64)),
            ),
        |world, m| {
            let watts = *m.get_one::<f64>("watts").expect("required");
            if !(0.0..=2000.0).contains(&watts) {
                return Err("target must be between 0 and 2000 W".into());
            }
            session_mut(world)?
                .devices
                .trainer
                .set_mode(ocw_client::trainer::TrainerMode::Erg { target_w: watts });
            Ok(format!("trainer mode ERG {watts:.0} W"))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("workout")
            .about("Structured workouts in ERG mode: start --example <name>, stop, skip, pause, resume, status, list")
            .subcommand_required(true)
            .subcommand(
                Command::new("start")
                    .about("Start a bundled example (or the loaded workout again)")
                    .arg(
                        Arg::new("example")
                            .long("example")
                            .help("short-demo, sweet-spot, two-by-five, over-unders"),
                    ),
            )
            .subcommand(Command::new("list").about("List the bundled examples"))
            .subcommand(Command::new("stop").about("Stop the workout; the trainer returns to its previous mode"))
            .subcommand(Command::new("skip").about("Skip to the next step"))
            .subcommand(Command::new("pause").about("Pause the workout clock"))
            .subcommand(Command::new("resume").about("Resume after workout pause"))
            .subcommand(Command::new("status").about("Show the step, target and time left")),
        |world, m| {
            let d = &mut session_mut(world)?.devices;
            let ftp = d.ftp_w;
            let Some((sub, sm)) = m.subcommand() else {
                return Err("expected a subcommand".into());
            };
            match sub {
                "start" => {
                    if let Some(e) = sm.get_one::<String>("example") {
                        d.workout.load(ocw_client::workout::example(e)?)?;
                    }
                    d.workout.start()
                }
                "list" => Ok(workout_list()),
                "stop" => d.workout.stop(&mut d.trainer),
                "skip" => d.workout.skip(ftp),
                "pause" => d.workout.pause(),
                "resume" => d.workout.resume(),
                "status" => d.workout.status(ftp),
                other => Err(format!("unknown subcommand {other}")),
            }
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("net.stats").about("Show connection statistics"),
        |world, _| {
            Ok(world
                .get_resource::<Session>()
                .ok_or(NO_RIDE)?
                .0
                .stats_text())
        },
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::RemoteOptions;
    use ocw_render::console::ConsoleCorePlugin;

    /// The glue without a window or GPU: the session runs from Bevy's
    /// frame time, the view gets the riders and the sky, and the console
    /// commands reach the session.
    /// The account's workshop in the browser (spec 14 Phase 4, 4O part
    /// 3; B6 parity): signed in, *Workshop* opens the desktop's workshop
    /// on the account – its balance and starter bike, marked "account" –
    /// and a purchase goes to the account without waiting (natively there
    /// is no `fetch()`, so it is answered as offline).
    #[test]
    fn a_signed_in_rider_gets_the_accounts_workshop() {
        use ocw_account_api::workshop::{Garage, WorkshopState as Api};
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::input::InputPlugin, ConsoleCorePlugin))
            .insert_resource(Time::<Fixed>::from_hz(f64::from(ocw_core::SIM_TICK_HZ)))
            .insert_resource(RideView::new(ocw_world::Route::test_hills()))
            .add_plugins(WebSessionPlugin {
                config: SessionConfig::default(),
            })
            .add_plugins(crate::ui::WebUiPlugin::default());
        let frames = |app: &mut App, n: usize| {
            for _ in 0..n {
                app.update();
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        };
        let run = |app: &mut App, line: &str| {
            app.world_mut().resource_mut::<ConsoleState>().queue(line);
            app.update();
            app.update();
            app.world().resource::<ConsoleState>().log().join("\n")
        };
        frames(&mut app, 20);
        // Signed out everything can be looked at, nothing changed (4T): the
        // button says why, a line is refused.
        run(&mut app, "workshop open");
        run(&mut app, "workshop.page helmet --choose helmet.light.top");
        // (Pressed once the camera has arrived.)
        frames(&mut app, 400);
        let page = app.world().resource::<ocw_render::workshop::WorkshopView>();
        let page = page.page.clone().expect("the page opens");
        assert_eq!(page.buy.unwrap().buttons[0].label, "Sign in to change");
        assert!(run(&mut app, "workshop.buy helmet.light.top").contains("log in to customize"));
        run(&mut app, "workshop close");
        // Signed in (the page's redirect sign-in needs a browser).
        let mut a = crate::account::WebAccount::default();
        a.issuer = Some("http://127.0.0.1:9".into());
        a.session = Some(ocw_auth::client::Session {
            issuer: "http://127.0.0.1:9".into(),
            client_id: ocw_auth::CLIENT_WEB.into(),
            access_token: "token".into(),
            access_expires_at: i64::MAX / 2,
            refresh_token: None,
            account_id: "acc-dora".into(),
            name: "Dora Downhill".into(),
            providers: vec!["google".into()],
        });
        a.state = ocw_client::account::AccountState::SignedIn {
            name: "Dora Downhill".into(),
            providers: vec![ocw_auth::Provider::Google],
        };
        app.insert_resource(a);
        frames(&mut app, 3);
        let label = |app: &App| {
            let s = app.world().resource::<ocw_ui::workshop::WorkshopState>();
            ocw_ui::workshop::whose_hearts(s)
        };
        assert!(label(&app).contains("connecting"), "{}", label(&app));
        // The backend's answer (a fetch() in the page).
        let ws = app
            .world()
            .resource::<crate::workshop::WebWorkshop>()
            .clone();
        let answer = |ws: &crate::workshop::WebWorkshop| {
            ws.lock().synced_ok(
                Api {
                    account: "acc-dora".into(),
                    hearts: 5000,
                    garage: Garage::starter("Dora Downhill"),
                    ledger: vec![],
                    at: 1,
                },
                1_800_000_000,
            );
        };
        answer(&ws);
        frames(&mut app, 3);
        assert!(
            app.world()
                .resource::<ocw_ui::workshop::WorkshopState>()
                .wallet
                .is_account()
        );
        assert_eq!(label(&app), "account");
        run(&mut app, "workshop open");
        assert!(
            app.world()
                .resource::<ocw_ui::workshop::WorkshopState>()
                .scene
                .is_some(),
            "the workshop opens"
        );
        // Opening it asks the backend again (answered here).
        answer(&ws);
        frames(&mut app, 2);
        let log = run(&mut app, "workshop.buy wheels.road-alloy.mid");
        assert!(log.contains("sent to your account"), "{log}");
        frames(&mut app, 3);
        assert_eq!(label(&app), "account (saving …)");
        // Every answer gets lost: sent again with the same key, then said.
        for _ in 0..2000 {
            frames(&mut app, 1);
            let mut i = ws.lock();
            if i.acting {
                let key = i.keys.last().unwrap().clone();
                i.acted("acc-dora", &key, Err((true, "down".into())), 2);
            }
        }
        let keys = ws.lock().keys.clone();
        assert!(
            keys.len() == 3 && keys.iter().all(|k| *k == keys[0]),
            "{keys:?}"
        );
        let log = app.world().resource::<ConsoleState>().log().join("\n");
        assert!(log.contains("No answer from your account"), "{log}");
        assert_eq!(label(&app), "account, offline (read-only)");
    }

    #[test]
    fn the_plugin_rides_headless() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::input::InputPlugin, ConsoleCorePlugin))
            .insert_resource(Time::<Fixed>::from_hz(f64::from(ocw_core::SIM_TICK_HZ)))
            .insert_resource(RideView::new(ocw_world::Route::test_hills()))
            .add_plugins(WebSessionPlugin {
                config: SessionConfig::default(),
            })
            // The sky from the shared time machine (B6).
            .add_plugins(crate::ui::WebUiPlugin::default());
        let start = std::time::Instant::now();
        while start.elapsed() < std::time::Duration::from_millis(800) {
            app.update();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let session = &app.world().resource::<Session>().0;
        assert!(session.ticks > 20, "{}", session.ticks);
        assert!(session.client.rider_id().is_some());
        let view = app.world().resource::<RideView>();
        assert_eq!(view.riders.len(), 1 + crate::session::DEFAULT_BOTS as usize);
        assert!(view.sky.is_some());
        assert!(
            view.status
                .starts_with("Virtual trainer 200 W | trainer SIM")
        );
        app.world_mut()
            .resource_mut::<ConsoleState>()
            .queue("sim.power 260");
        app.update();
        app.update();
        assert_eq!(app.world().resource::<Session>().0.power_w(), 260.0);
        // Spec 4.7.5 W6: the HUD's clock is in the zone where the rider
        // is – a made-up position across the border (Elvas, Portugal;
        // the test route starts in Vaduz's zone) names its zone on the
        // HUD; back at the rider's own place it does not.
        for (line, zone) in [
            ("sky.at 38.88 -7.16", "Europe/Lisbon"),
            ("sky.at", ocw_sky::zone::DEFAULT_ZONE),
        ] {
            app.world_mut().resource_mut::<ConsoleState>().queue(line);
            app.update();
            app.update();
            let p = app.world().resource::<ocw_ui::timemachine::WorldPlace>();
            assert_eq!(p.zone.id(), zone, "{line}");
            let sky = app.world().resource::<RideView>().sky.clone().unwrap();
            let abbr = ocw_sky::Zone::get("Europe/Lisbon")
                .unwrap()
                .abbreviation(sky.sky.instant);
            assert_eq!(
                sky.hud.ends_with(&format!(" {abbr}")),
                zone == "Europe/Lisbon",
                "{line}: {}",
                sky.hud
            );
        }
        // The anonymous rider's mirror is locked (spec 4C, Phase 10 Q5).
        for line in ["character --skin 3", "workshop open"] {
            app.world_mut().resource_mut::<ConsoleState>().queue(line);
            app.update();
            let log = app.world().resource::<ConsoleState>().log().join("\n");
            assert!(log.contains("log in to customize"), "{line}: {log}");
        }
        let me = app.world().resource::<RideView>().riders[0].look;
        assert_eq!(me, Some(ocw_core::RiderLook::anonymous()));
        // The trainer commands (B4), as on the desktop.
        for (line, want) in [
            ("erg.target 230", "trainer mode ERG 230 W"),
            ("trainer.mode erg", "trainer mode ERG 230 W"),
            ("trainer.difficulty 80", "trainer difficulty 80 %"),
            ("trainer.mode sim", "trainer mode SIM"),
            (
                "devices.connect trainer",
                "error: no Web Bluetooth outside the browser (trainer)",
            ),
            ("devices.forget nope", "error: no device nope"),
        ] {
            app.world_mut().resource_mut::<ConsoleState>().queue(line);
            app.update();
            let log = app.world().resource::<ConsoleState>().log();
            assert_eq!(log.last().map(String::as_str), Some(want), "{line}");
        }
        let list = {
            app.world_mut()
                .resource_mut::<ConsoleState>()
                .queue("devices.list");
            app.update();
            app.world().resource::<ConsoleState>().log().join("\n")
        };
        assert!(list.contains("running: none (virtual trainer)"), "{list}");
        // A workout drives ERG; the panel shows in the view.
        app.world_mut()
            .resource_mut::<ConsoleState>()
            .queue("workout start --example short-demo");
        app.update();
        app.update();
        let s = &app.world().resource::<Session>().0;
        assert!(
            matches!(
                s.devices.trainer.mode(),
                ocw_client::trainer::TrainerMode::Erg { .. }
            ),
            "{}",
            s.devices.trainer.mode()
        );
        assert!(app.world().resource::<RideView>().workout.is_some());
        let json: serde_json::Value =
            serde_json::from_str(&devices_json(&app.world().resource::<Session>().0)).unwrap();
        assert_eq!(json["virtual"], true);
        assert!(json["last_command"]["erg_w"].is_number(), "{json}");
        assert!(workout_list().contains("--example sweet-spot"));
    }

    /// The HUD's status line (spec 3.2 *The status line*, H1) through the
    /// browser app's glue: a ride on the in-memory server, the shared view
    /// filler and the HUD – the speed, the power, the road, the distance
    /// to go of the route; no flight line over it.
    #[test]
    fn the_hud_shows_the_status_line_on_a_ride() {
        use ocw_render::status_line::{Field, HudStatus};
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::input::InputPlugin, ConsoleCorePlugin))
            .insert_resource(Time::<Fixed>::from_hz(f64::from(ocw_core::SIM_TICK_HZ)))
            .insert_resource(RideView::new(ocw_world::Route::test_hills()))
            .add_plugins(WebSessionPlugin {
                config: SessionConfig::default(),
            })
            .add_plugins(crate::ui::WebUiPlugin::default())
            .add_plugins(ocw_render::hud::HudPlugin);
        let start = std::time::Instant::now();
        while start.elapsed() < std::time::Duration::from_millis(800) {
            app.update();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let status = app.world().resource::<HudStatus>().clone();
        let line = status.line.expect("a status line while riding");
        for f in [
            Field::Speed,
            Field::Power,
            Field::Grade,
            Field::Time,
            Field::Distance,
            Field::ToGo,
            Field::Road,
        ] {
            assert!(line.has(f), "{f:?}: {:?}", line.fields());
        }
        assert_eq!(status.rows.len(), 1, "one desktop row");
        assert_eq!(status.rows[0][..2], [Field::Speed, Field::Power]);
        assert!(
            status.text.contains("km/h") && status.text.contains("road Test Hills"),
            "{}",
            status.text
        );
        let boxes = app.world().resource::<ocw_render::hud::HudBoxes>();
        assert_eq!(boxes.text.lines().next(), status.text.lines().next());
        // The trainer's line is on the navi's Status screen (spec 3.2 H2),
        // not in the HUD text, also with the HUD details.
        app.world_mut()
            .resource_mut::<ConsoleState>()
            .queue("hud.details on");
        app.update();
        app.update();
        let boxes = app.world().resource::<ocw_render::hud::HudBoxes>();
        assert!(!boxes.text.contains("Virtual trainer"), "{}", boxes.text);
        let screen = ocw_render::navi_screens::screen_view(
            ocw_render::navi_screens::NaviScreen::Status,
            &Default::default(),
            &ocw_render::navi_screens::FieldSource {
                view: app.world().resource::<RideView>(),
                track: None,
                climb: None,
                totals: &Default::default(),
                units: ocw_render::hud::Units::Metric,
            },
        )
        .expect("a Status screen while riding")
        .text();
        assert!(screen.contains("Device Virtual trainer"), "{screen}");
    }

    /// The start cover waits for the ground around the rider (14I *The
    /// start on a standalone headset*): joined alone is not ready while
    /// its tiles are still built between the frames.
    #[test]
    fn the_start_cover_waits_for_the_ground() {
        use ocw_render::package::GroundMissing;
        use ocw_ui::start_cover::RideReady;
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::input::InputPlugin, ConsoleCorePlugin))
            .insert_resource(Time::<Fixed>::from_hz(f64::from(ocw_core::SIM_TICK_HZ)))
            .insert_resource(RideView::new(ocw_world::Route::test_hills()))
            .insert_resource(GroundMissing(true))
            .add_plugins(WebSessionPlugin {
                config: SessionConfig::default(),
            });
        let start = std::time::Instant::now();
        let joined = |app: &App| {
            let s = app.world().get_resource::<Session>();
            s.is_some_and(|s| s.0.client.rider_id().is_some())
        };
        while !joined(&app) && start.elapsed() < std::time::Duration::from_secs(60) {
            app.update();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(joined(&app));
        for _ in 0..3 {
            app.update();
            assert!(!app.world().resource::<RideReady>().0, "no ground yet");
        }
        app.insert_resource(GroundMissing(false));
        app.update();
        assert!(app.world().resource::<RideReady>().0);
    }

    /// A remote session (B3) through the plugin: the transport comes from
    /// [`MakeTransport`] (here the fake over an in-memory server), the HUD
    /// says "Connecting" until the link is up, the view gets the server's
    /// riders, no dev commands, `net.stats` and the page's JSON.
    #[test]
    fn the_plugin_rides_on_a_remote_server_headless() {
        use crate::session::tests::{FakeNet, FakeTransport};
        let game = std::sync::Arc::new(std::sync::Mutex::new(ocw_server::GameServer::new(
            ocw_world::Route::test_hills(),
            ocw_server::ServerConfig {
                bots: 2,
                ..Default::default()
            },
        )));
        let g = game.clone();
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::input::InputPlugin, ConsoleCorePlugin))
            .insert_resource(Time::<Fixed>::from_hz(f64::from(ocw_core::SIM_TICK_HZ)))
            .insert_resource(RideView::new(ocw_world::Route::test_hills()))
            .insert_resource(MakeTransport(std::sync::Arc::new(move |_| {
                let mut t = FakeTransport::new(g.clone(), FakeNet::Normal);
                // Up after the first frames: "Connecting" shows first.
                t.connect_after_s = 0.2;
                Box::new(t)
            })))
            .add_plugins(WebSessionPlugin {
                config: SessionConfig {
                    name: "Browser".into(),
                    remote: Some(RemoteOptions {
                        url: "https://127.0.0.1:47801/ocw/1".into(),
                        cert_hashes: Vec::new(),
                    }),
                    ..SessionConfig::default()
                },
            });
        app.update();
        assert!(app.world().resource::<Session>().0.is_remote());
        assert_eq!(
            app.world().resource::<RideView>().notice.as_deref(),
            Some("Connecting to the server …")
        );
        let start = std::time::Instant::now();
        while start.elapsed() < std::time::Duration::from_millis(1500) {
            app.update();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let view = app.world().resource::<RideView>();
        assert_eq!(view.riders.len(), 3, "the browser and two bots");
        assert!(view.notice.is_none(), "{:?}", view.notice);
        assert_eq!(
            app.world().resource::<ConsoleState>().permission,
            Permission::User
        );
        assert!(
            game.lock()
                .unwrap()
                .session()
                .snapshot()
                .iter()
                .any(|r| r.name == "Browser" && r.power_w == 200.0)
        );
        // The page's JSON (published twice a second; other tests publish
        // too, so only its shape is checked here).
        let json: serde_json::Value = serde_json::from_str(&net_stats_json()).unwrap();
        assert!(json.get("remote").is_some());
        let own: serde_json::Value =
            serde_json::from_str(&app.world().resource::<Session>().0.stats_json()).unwrap();
        assert_eq!(own["others_seen"].as_array().unwrap().len(), 2);
    }

    /// A world app (B2) over an in-memory server and OPFS stand-in.
    fn world_app(store: std::sync::Arc<ocw_worldstore::stream::MemoryStore>) -> App {
        world_app_on(crate::world::tests::server(), store)
    }

    /// [`world_app`] on the files site `site`.
    fn world_app_on(
        site: ocw_worldstore::stream::MemoryFetch,
        store: std::sync::Arc<ocw_worldstore::stream::MemoryStore>,
    ) -> App {
        use crate::world::tests::{driver, options};
        let opts = options();
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::input::InputPlugin, ConsoleCorePlugin))
            .insert_resource(Time::<Fixed>::from_hz(f64::from(ocw_core::SIM_TICK_HZ)))
            .insert_resource(RideView::new(ocw_world::Route::test_hills()))
            .insert_resource(driver(site, store, &opts))
            .add_plugins(WebSessionPlugin {
                config: SessionConfig {
                    world: Some(opts),
                    bots: 1,
                    power_w: 400.0,
                    ..SessionConfig::default()
                },
            });
        app
    }

    /// A world app with the route library (spec 2.7 Q1 (a)): `opts` and
    /// the library's site (`None`: offline) over the page's storage.
    fn library_app(
        opts: crate::world::WorldOptions,
        site: Option<ocw_worldstore::stream::MemoryFetch>,
        routes: std::sync::Arc<ocw_worldstore::stream::MemoryStore>,
    ) -> App {
        use crate::world::tests::{driver, server};
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::input::InputPlugin, ConsoleCorePlugin))
            .insert_resource(Time::<Fixed>::from_hz(f64::from(ocw_core::SIM_TICK_HZ)))
            .insert_resource(RideView::new(ocw_world::Route::test_hills()))
            .insert_resource(driver(
                server(),
                std::sync::Arc::new(ocw_worldstore::stream::MemoryStore::default()),
                &opts,
            ))
            .insert_resource(crate::routes::NativeRouteSite {
                fetch: site,
                store: routes,
            })
            .add_plugins(WebSessionPlugin {
                config: SessionConfig {
                    world: Some(opts),
                    bots: 0,
                    power_w: 300.0,
                    ..SessionConfig::default()
                },
            });
        app
    }

    /// Navi → Routes in the browser (spec 2.7 Q1 (a)): the page's world
    /// package's route, then the library's routes of that world (its twin
    /// of the package route and another world's route are not listed);
    /// a chosen route is fetched with the page's fetch, checked by SHA-256
    /// against the signed index and kept in the page's storage, then the
    /// page starts again with `?route=<library id>` – which rides it, also
    /// offline from the kept file; a file that does not match is refused,
    /// not kept, and noted in the list.
    #[test]
    fn the_browser_route_list_fetches_checks_keeps_and_rides_library_routes() {
        use crate::routes::{OpenedRoute, WebRouteLibrary};
        use ocw_world::gpx::{Gpx, GpxPoint};
        use ocw_world::manifest::{RootKeyPair, SigningKeyPair};
        use ocw_worldstore::route_library::{LibraryRoute, RouteIndex, page};
        let now = ocw_server::unix_now_ms() / 1000;
        let root = RootKeyPair::from_seed("Browser route library test root", [51; 32]);
        let cert = root.certify(
            "browser routes",
            SigningKeyPair::public_key_of([52; 32]),
            now - 3600,
            now + 86_400,
        );
        let key = SigningKeyPair::new([52; 32], cert).unwrap();
        // GPS tracks along the strip's road (z = 500).
        let proj = crate::world::tests::package().projection();
        let track = |name: &str, from: f64, to: f64| {
            let pts: Vec<GpxPoint> = (0..=((to - from) / 10.0) as usize)
                .map(|i| {
                    let (lat, lon) = proj.unproject([from + i as f64 * 10.0, 501.5]);
                    GpxPoint {
                        lat,
                        lon,
                        ele: None,
                    }
                })
                .collect();
            Gpx::to_text(name, &pts)
        };
        let sprint = track("Ada's sprint", 1000.0, 3000.0);
        let bent = track("Bent road", 1500.0, 2500.0);
        let entry = |id: &str, world: &str, name: &str, bytes: &str| LibraryRoute {
            id: id.into(),
            version: 1,
            world: world.into(),
            name: name.into(),
            length_m: 2000.0,
            climb_m: 0.0,
            sha256: ocw_world::manifest::sha256(bytes.as_bytes()).to_string(),
            size: bytes.len() as u64,
            path: LibraryRoute::standard_path(id, 1),
        };
        let index = RouteIndex::new(
            now - 60,
            vec![
                entry("strip/ada-sprint", "test/strip", "Ada's sprint", &sprint),
                // The package's own route: listed once (the package's).
                entry(
                    "strip/vaduz-malbun",
                    "test/strip",
                    "Vaduz - Malbun",
                    &sprint,
                ),
                // Its file on the site is not the one signed for.
                entry("strip/bent", "test/strip", "Bent road", &bent),
                entry("hills/ridge", "fiction/hills", "Bea's ridge", &sprint),
            ],
        );
        let site = || {
            ocw_worldstore::stream::MemoryFetch::with([
                (
                    "routes/routes.json".to_string(),
                    index.to_signed_json(&key).into_bytes(),
                ),
                (
                    "routes/strip/ada-sprint/1/route.gpx".to_string(),
                    sprint.clone().into_bytes(),
                ),
                (
                    "routes/strip/bent/1/route.gpx".to_string(),
                    bent.replace("Bent", "Bend").into_bytes(),
                ),
            ])
        };
        let opts = |route: &str| crate::world::WorldOptions {
            route: Some(route.into()),
            library: Some("routes/routes.json".into()),
            trust_roots: vec![root.public().public_key.0],
            ..crate::world::tests::options()
        };
        let store = std::sync::Arc::new(ocw_worldstore::stream::MemoryStore::default());
        let mut app = library_app(opts("vaduz-malbun"), Some(site()), store.clone());
        run_for(&mut app, 300);
        assert!(app.world().contains_resource::<Session>(), "riding");
        let labels = |app: &App| -> Vec<String> {
            crate::ui::route_rows(app.world())
                .iter()
                .map(|r| format!("{}: {}", r.label, r.value.clone().unwrap_or_default()))
                .collect()
        };
        assert_eq!(
            labels(&app),
            [
                "Vaduz–Malbun: 4.8 km",
                "Ada's sprint: 2.0 km, download",
                "Bent road: 2.0 km, download",
            ]
        );
        // The rows run the browser's commands.
        let rows = crate::ui::route_rows(app.world());
        assert_eq!(
            rows[1].confirm,
            Some(ocw_client::menu::pages::Activate::Ask(
                "ride.library-route \"strip/ada-sprint\"".into()
            ))
        );
        // The bent file: refused, not kept, a note in the list; the page
        // stays.
        let console = |app: &mut App, line: &str| {
            app.world_mut().resource_mut::<ConsoleState>().queue(line);
            app.update();
            app.update();
        };
        console(&mut app, "ride.library-route strip/bent");
        let lib = app.world().resource::<WebRouteLibrary>().clone();
        assert!(
            lib.error().is_some_and(|e| e.contains("SHA-256")),
            "{:?}",
            lib.error()
        );
        assert!(!store.names().iter().any(|n| n.contains("bent")));
        assert!(
            labels(&app)
                .iter()
                .any(|l| l.starts_with("Library route failed")),
            "{:?}",
            labels(&app)
        );
        assert_eq!(app.world().resource::<OpenedRoute>().0, None);
        // Another world's route is not ridden here.
        assert!(crate::routes::choose(app.world_mut(), "hills/ridge").is_err());
        // Ada's sprint: fetched, checked, kept; the page starts again on it.
        console(&mut app, "ride.library-route strip/ada-sprint");
        assert_eq!(
            app.world().resource::<OpenedRoute>().0.as_deref(),
            Some("strip/ada-sprint")
        );
        let kept = page::store_name(&index.routes[0]);
        assert_eq!(
            store.files.lock().unwrap().get(&kept).map(Vec::as_slice),
            Some(sprint.as_bytes())
        );
        assert!(
            labels(&app).contains(&"Ada's sprint: 2.0 km, library".to_string()),
            "{:?}",
            labels(&app)
        );
        assert_eq!(
            crate::route_query(
                "?world=test/strip&route=vaduz-malbun&free=1&bots=1",
                "strip/ada-sprint"
            ),
            "?world=test/strip&bots=1&route=strip/ada-sprint"
        );
        // The new page: `?route=<library id>` rides the kept route –
        // offline (no site): the kept index and file.
        let (c, _) = crate::parse_query(
            "world=test/strip&route=strip/ada-sprint&routes=routes/routes.json",
            true,
        );
        let w = c.world.unwrap();
        assert_eq!(w.route.as_deref(), Some("strip/ada-sprint"));
        assert_eq!(w.library.as_deref(), Some("routes/routes.json"));
        let mut again = library_app(opts("strip/ada-sprint"), None, store.clone());
        run_for(&mut again, 400);
        let session = &again.world().resource::<Session>().0;
        let plan = session.client.route_plan().expect("a route ride");
        assert_eq!(plan.name, "Ada's sprint");
        assert!(
            (plan.length_m() - 2000.0).abs() < 60.0,
            "{}",
            plan.length_m()
        );
        assert!(
            crate::world::stages()
                .iter()
                .any(|l| l.contains("ride prepared: library route Ada's sprint (strip/ada-sprint)")),
        );
        // A library route this page does not keep, offline: the load says why.
        let mut gone = library_app(opts("strip/bent"), None, store.clone());
        run_for(&mut gone, 200);
        let why = gone
            .world()
            .resource::<crate::world::WorldStream>()
            .failed_to_load()
            .expect("not loaded");
        assert!(why.contains("not kept on this page"), "{why}");
    }

    /// Spec 4.7.5 E4a, as the rider sees it in the browser: a signed grid
    /// whose root needs a newer app fails to load, and the page's loading
    /// screen says "This world needs Open Cycling World X.Y or newer –
    /// please update" right under its heading (the details below).
    #[test]
    fn a_grid_for_a_newer_app_asks_for_an_update_on_the_loading_screen() {
        use crate::world::{NativeGridDriver, WorldStream};
        use ocw_world::grid::root;
        use ocw_world::manifest::{RootKeyPair, SigningKeyPair};
        use ocw_worldstore::stream::progress::Stage;
        let now = ocw_server::unix_now_ms() / 1000;
        let rk = RootKeyPair::from_seed("Newer app test root", [75; 32]);
        let cert = rk.certify(
            "newer app",
            SigningKeyPair::public_key_of([76; 32]),
            now - 3600,
            now + 86_400,
        );
        let key = SigningKeyPair::new([76; 32], cert).unwrap();
        let version = "2026.12.20";
        let site_url = format!("https://grid.invalid/worlds/grid/{version}/");
        let mut built = root::build(None, None, version, now).unwrap();
        built.root.min_app = Some("999.1".into());
        let site_files = vec![(
            format!("{site_url}{}", root::ROOT_FILE),
            root::to_signed_json(&built.root, &key).into_bytes(),
        )];
        let site = || ocw_worldstore::stream::MemoryFetch::with(site_files.clone());
        let opts = crate::world::WorldOptions {
            trust_roots: vec![rk.public().public_key.0],
            free_ride: true,
            route: None,
            ..crate::world::WorldOptions::new(&format!("{site_url}root.json#32N"))
        };
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::input::InputPlugin, ConsoleCorePlugin))
            .insert_resource(Time::<Fixed>::from_hz(f64::from(ocw_core::SIM_TICK_HZ)))
            .insert_resource(RideView::new(ocw_world::Route::test_hills()))
            .add_plugins(WebSessionPlugin {
                config: SessionConfig {
                    world: Some(opts.clone()),
                    bots: 0,
                    power_w: 200.0,
                    ..SessionConfig::default()
                },
            });
        let shared = app.world().resource::<WorldStream>().shared.clone();
        let store = std::sync::Arc::new(ocw_worldstore::stream::MemoryStore::default());
        let e = NativeGridDriver::open(site, store, &opts, false, &shared)
            .err()
            .expect("refused for its min_app");
        // The page's failure path (`crate::browser::drive`).
        {
            let mut s = shared.lock().expect("not poisoned");
            s.progress.stage = Stage::Failed;
            s.progress.error = Some(e);
        }
        for _ in 0..3 {
            app.update();
        }
        let notice = "This world needs Open Cycling World 999.1 or newer – please update";
        let screen = app
            .world()
            .resource::<crate::loading::Loading>()
            .screen
            .text();
        let lines: Vec<&str> = screen.lines().collect();
        assert_eq!(lines.get(1).copied(), Some(notice), "{screen}");
        assert!(
            app.world()
                .resource::<WorldStream>()
                .failed_to_load()
                .is_some_and(|w| w.contains(notice))
        );
    }

    /// The browser's route choice on a grid (spec 4.7.4 *The route list in
    /// the root*), at the app layer: a made-up signed grid whose files
    /// site serves the root and the block manifests but no graph block –
    /// Navi → Routes lists the zone's routes from the root, with length,
    /// before (here: without) any block; the page's world id is the shared
    /// grid world id.
    #[test]
    fn the_route_choice_on_a_grid_comes_from_the_root_before_any_block() {
        use crate::world::{NativeGridDriver, WorldStream};
        use ocw_world::geo::{Projection, UtmFrame, UtmZone};
        use ocw_world::grid::files::{GridIndex, INDEX_FORMAT, grid_files};
        use ocw_world::grid::root;
        use ocw_world::manifest::{RootKeyPair, SigningKeyPair};
        let now = ocw_server::unix_now_ms() / 1000;
        let rk = RootKeyPair::from_seed("Route list test root", [73; 32]);
        let cert = rk.certify(
            "route list",
            SigningKeyPair::public_key_of([74; 32]),
            now - 3600,
            now + 86_400,
        );
        let key = SigningKeyPair::new([74; 32], cert).unwrap();
        let mut pkg = crate::world::tests::package();
        pkg.set_projection(Projection::Utm(UtmFrame {
            zone: UtmZone::new(32, false).unwrap(),
            easting0: 766_000.0,
            northing0: 5_232_000.0,
        }));
        let pkg = ocw_world::WorldPackage::from_bytes(&pkg.to_bytes()).unwrap();
        let (zone, _files) = grid_files(&pkg).unwrap();
        assert_eq!(zone.routes.len(), 1, "the cut lists the route");
        let version = "2026.12.15";
        let site_url = format!("https://grid.invalid/worlds/grid/{version}/");
        let index = GridIndex {
            format: INDEX_FORMAT,
            version: version.into(),
            source: pkg.name.clone(),
            zones: vec![zone],
        };
        let built = root::build(Some(&index), None, version, now).unwrap();
        // The root and the block manifests – no graph block, no tile.
        let mut site_files: Vec<(String, Vec<u8>)> = built
            .files
            .iter()
            .map(|(p, b)| (format!("{site_url}{p}"), b.clone()))
            .collect();
        site_files.push((
            format!("{site_url}{}", root::ROOT_FILE),
            root::to_signed_json(&built.root, &key).into_bytes(),
        ));
        let site = || ocw_worldstore::stream::MemoryFetch::with(site_files.clone());
        let opts = crate::world::WorldOptions {
            trust_roots: vec![rk.public().public_key.0],
            free_ride: true,
            route: None,
            near: Some([100.0, 500.0]),
            ..crate::world::WorldOptions::new(&format!("{site_url}root.json#32N"))
        };
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::input::InputPlugin, ConsoleCorePlugin))
            .insert_resource(Time::<Fixed>::from_hz(f64::from(ocw_core::SIM_TICK_HZ)))
            .insert_resource(RideView::new(ocw_world::Route::test_hills()))
            .add_plugins(WebSessionPlugin {
                config: SessionConfig {
                    world: Some(opts.clone()),
                    bots: 0,
                    power_w: 200.0,
                    ..SessionConfig::default()
                },
            });
        let shared = app.world().resource::<WorldStream>().shared.clone();
        let store = std::sync::Arc::new(ocw_worldstore::stream::MemoryStore::default());
        let e = NativeGridDriver::open(site, store, &opts, false, &shared)
            .err()
            .expect("no graph block on the site");
        assert!(e.contains("ocwblock") || e.contains("404"), "{e}");
        let rows = crate::ui::route_rows(app.world());
        assert_eq!(
            rows.iter()
                .map(|r| (r.label.as_str(), r.value.as_deref()))
                .collect::<Vec<_>>(),
            [("Vaduz–Malbun", Some("4.8 km")), ("Import GPX ...", None)],
            "the root's route list, before any block; the GPX import on a grid (2.7)"
        );
        assert_eq!(
            rows[0].confirm,
            Some(ocw_client::menu::pages::Activate::Ask(
                "ride.route \"Vaduz–Malbun\"".into()
            ))
        );
        // The world id both apps name this grid by.
        let s = &built.root.zones[0];
        assert_eq!(
            ocw_world::grid::world_id(&ocw_world::grid::GridWorldName {
                zone: &s.zone,
                name: &s.name,
                version,
                root_sha256: None,
            }),
            "grid/32n/strip"
        );
    }

    /// A phone's Tenerife ride of 2026-12-23 (spec 10G *Where a phone's
    /// memory goes*): `?route=` on a grid read all 64 graph blocks before
    /// the ride began, 800 MB of memory for a climb through a few. The page
    /// opens with the route's blocks, rides the whole route and holds them.
    #[test]
    fn a_grid_route_ride_opens_with_its_routes_blocks_only() {
        use crate::world::{NativeGridDriver, RoadsToOpen, WorldStream};
        use ocw_world::RouteStep;
        use ocw_world::grid::files::{GridIndex, INDEX_FORMAT, grid_files};
        use ocw_world::grid::root;
        use ocw_world::manifest::{RootKeyPair, SigningKeyPair};
        let now = ocw_server::unix_now_ms() / 1000;
        let rk = RootKeyPair::from_seed("Route blocks test root", [77; 32]);
        let cert = rk.certify(
            "route blocks",
            SigningKeyPair::public_key_of([78; 32]),
            now - 3600,
            now + 86_400,
        );
        let key = SigningKeyPair::new([78; 32], cert).unwrap();
        // Seven blocks in a row; the route rides 10 km in the middle.
        let mut pkg = ocw_worldstore::stream::made_up::package(400.0, 1);
        let g = pkg.graph.clone().unwrap();
        pkg.routes = vec![ocw_world::GraphRoute {
            name: "Ada's Mile".into(),
            steps: g.edges[50..75]
                .iter()
                .map(|e| RouteStep::Edge {
                    id: e.id,
                    from_m: 0.0,
                    to_m: e.length_m(),
                })
                .collect(),
            is_loop: false,
            off_road: Default::default(),
        }];
        let (zone, files) = grid_files(&pkg).unwrap();
        let total = zone.blocks.len();
        let version = "2026.12.23";
        let site_url = format!("https://grid.invalid/worlds/grid/{version}/");
        let index = GridIndex {
            format: INDEX_FORMAT,
            version: version.into(),
            source: pkg.name.clone(),
            zones: vec![zone],
        };
        let built = root::build(Some(&index), None, version, now).unwrap();
        let mut site_files: Vec<(String, Vec<u8>)> = files
            .iter()
            .chain(&built.files)
            .map(|(p, b)| (format!("{site_url}{p}"), b.clone()))
            .collect();
        site_files.push((
            format!("{site_url}{}", root::ROOT_FILE),
            root::to_signed_json(&built.root, &key).into_bytes(),
        ));
        let site = || ocw_worldstore::stream::MemoryFetch::with(site_files.clone());
        let opts = crate::world::WorldOptions {
            trust_roots: vec![rk.public().public_key.0],
            route: Some("Ada's Mile".into()),
            residency: ocw_worldstore::stream::resident::Residency {
                fetch_radius: 1,
                keep_radius: 2,
                budget_bytes: u64::MAX,
            },
            ..crate::world::WorldOptions::new(&format!("{site_url}root.json#32N"))
        };
        for remote in [false, true] {
            assert_eq!(
                opts.roads_to_open(remote),
                RoadsToOpen::Along("Ada's Mile".into())
            );
        }
        // An uploaded route's name says nothing: the whole zone.
        let uploaded = crate::world::WorldOptions {
            route_from_server: true,
            ..opts.clone()
        };
        assert_eq!(uploaded.roads_to_open(true), RoadsToOpen::Whole);
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::input::InputPlugin, ConsoleCorePlugin))
            .insert_resource(Time::<Fixed>::from_hz(f64::from(ocw_core::SIM_TICK_HZ)))
            .insert_resource(RideView::new(ocw_world::Route::test_hills()))
            .add_plugins(WebSessionPlugin {
                config: SessionConfig {
                    world: Some(opts.clone()),
                    bots: 0,
                    power_w: 200.0,
                    ..SessionConfig::default()
                },
            });
        let shared = app.world().resource::<WorldStream>().shared.clone();
        let store = std::sync::Arc::new(ocw_worldstore::stream::MemoryStore::default());
        let driver = NativeGridDriver::open(site, store, &opts, false, &shared).unwrap();
        app.insert_resource(driver);
        let start = std::time::Instant::now();
        while !app.world().contains_resource::<Session>() {
            assert!(start.elapsed().as_secs() < 20, "the ride never started");
            app.update();
        }
        let (held, all) = app.world().resource::<WorldStream>().lean_blocks().unwrap();
        assert_eq!(all, total);
        assert!(held < total && held <= 4, "{held} of {total} blocks");
        let session = &app.world().resource::<Session>().0;
        let plan = session.client.route_plan().expect("a route ride");
        assert!(
            (plan.length_m() - 10_000.0).abs() < 100.0,
            "{} m",
            plan.length_m()
        );
        assert_eq!(session.client.route_edges().len(), plan.steps.len());
    }

    /// The browser on a grid zone (spec 4.7.4 *The browser's lean grid
    /// ride*; the user's logs of 2026-12-14: the page loaded all 42 graph
    /// blocks of the Black Forest zone – 413 MB, a minute in Chrome, more
    /// than three in Firefox – before it connected, its progress line at
    /// "0.0 MB of 0.0 MB"): on a made-up signed grid of two blocks the
    /// ride opens with the block around its start only, connects with the
    /// tiles around the rider (not the zone's), its loading screen counts
    /// the blocks, then the next block comes as the rider nears it and
    /// the ride's road network grows – the same graph numbering and
    /// fingerprint as the whole zone's, so a shared server would take it.
    #[test]
    fn a_grid_ride_connects_with_the_blocks_around_its_start_and_grows() {
        use crate::world::{NativeGridDriver, WorldStream};
        use ocw_world::geo::{Projection, UtmFrame, UtmZone};
        use ocw_world::graph::{Edge, EdgeId, Oneway, RoadClass, VertexId};
        use ocw_world::grid::files::{GridIndex, INDEX_FORMAT, grid_files};
        use ocw_world::grid::root;
        use ocw_world::manifest::{RootKeyPair, SigningKeyPair};
        let now = ocw_server::unix_now_ms() / 1000;
        let rk = RootKeyPair::from_seed("Lean grid test root", [71; 32]);
        let cert = rk.certify(
            "lean grid",
            SigningKeyPair::public_key_of([72; 32]),
            now - 3600,
            now + 86_400,
        );
        let key = SigningKeyPair::new([72; 32], cert).unwrap();
        // The strip on UTM kilometre lines: the block line at x = 2000; a
        // spur in the second block.
        let mut pkg = crate::world::tests::package();
        pkg.routes.clear();
        pkg.set_projection(Projection::Utm(UtmFrame {
            zone: UtmZone::new(32, false).unwrap(),
            easting0: 766_000.0,
            northing0: 5_232_000.0,
        }));
        let mut g = (**pkg.graph.as_ref().unwrap()).clone();
        g.vertices.push([4900.0, 1500.0]);
        g.edges.push(Edge {
            id: EdgeId(8),
            from: VertexId(1),
            to: VertexId(2),
            points: vec![[4900.0, 500.0], [4900.0, 1500.0]],
            class: RoadClass::Tertiary,
            name: Some("Bea-Weg".into()),
            width_m: 5.0,
            bridge: false,
            tunnel: false,
            dead_end_m: None,
            boundary: false,
            oneway: Oneway::No,
            bike: Default::default(),
            osm_way: 2,
            profile: Vec::new(),
        });
        pkg.graph = Some(std::sync::Arc::new(g));
        let pkg = ocw_world::WorldPackage::from_bytes(&pkg.to_bytes()).unwrap();
        let (zone, files) = grid_files(&pkg).unwrap();
        assert_eq!(zone.blocks.len(), 2);
        // On 8 km blocks by vertex key the network's fingerprint is the
        // zone's road identity (spec 4.7.5 E1), the same for every part.
        let whole_fp = zone.road_identity();
        let site_url = "https://grid.invalid/worlds/grid/2026.12.14/";
        let mut site_files: Vec<(String, Vec<u8>)> = files
            .iter()
            .map(|(p, b)| (format!("{site_url}{p}"), b.clone()))
            .collect();
        let index = GridIndex {
            format: INDEX_FORMAT,
            version: "2026.12.14".into(),
            source: pkg.name.clone(),
            zones: vec![zone.clone()],
        };
        let built = root::build(Some(&index), None, "2026.12.14", now).unwrap();
        for (p, b) in &built.files {
            site_files.push((format!("{site_url}{p}"), b.clone()));
        }
        site_files.push((
            format!("{site_url}{}", root::ROOT_FILE),
            root::to_signed_json(&built.root, &key).into_bytes(),
        ));
        let site = || ocw_worldstore::stream::MemoryFetch::with(site_files.clone());
        let opts = crate::world::WorldOptions {
            trust_roots: vec![rk.public().public_key.0],
            free_ride: true,
            route: None,
            near: Some([100.0, 500.0]),
            residency: ocw_worldstore::stream::resident::Residency {
                fetch_radius: 1,
                keep_radius: 2,
                budget_bytes: u64::MAX,
            },
            ..crate::world::WorldOptions::new(&format!("{site_url}root.json#32N"))
        };
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::input::InputPlugin, ConsoleCorePlugin))
            .insert_resource(Time::<Fixed>::from_hz(f64::from(ocw_core::SIM_TICK_HZ)))
            .insert_resource(RideView::new(ocw_world::Route::test_hills()))
            .add_plugins(WebSessionPlugin {
                config: SessionConfig {
                    world: Some(opts.clone()),
                    bots: 0,
                    power_w: 200.0,
                    ..SessionConfig::default()
                },
            });
        let shared = app.world().resource::<WorldStream>().shared.clone();
        let store = std::sync::Arc::new(ocw_worldstore::stream::MemoryStore::default());
        let driver = NativeGridDriver::open(site, store, &opts, false, &shared).unwrap();
        // The loading screen counted the block it fetched.
        {
            let s = shared.lock().unwrap();
            let b = s.progress.blocks.clone().expect("blocks counted");
            assert_eq!((b.done, b.wanted.len(), b.zone_blocks), (1, 1, 2), "{b:?}");
            assert!(b.done_bytes > 0 && b.done_bytes == b.wanted_bytes);
            let lines = s.progress.lines().join("\n");
            assert!(lines.contains(": map blocks 1 of 1, "), "{lines}");
            assert!(lines.contains("(0 from cache)"), "{lines}");
            assert!(!lines.contains("first tiles: 0 of 0"), "{lines}");
            assert!(lines.contains("first tiles: after the roads"), "{lines}");
        }
        // Joining a room from a picked place (`pick=`, spec 4.7.5 *A start
        // picked in a room*): the blocks of the ride's start and of the
        // place are there before the hello.
        {
            let picked = crate::world::WorldOptions {
                shared: true,
                pick: Some(pkg.projection().unproject([4900.0, 900.0])),
                ..opts.clone()
            };
            let at = picked.start_place(&pkg).unwrap();
            assert!((at[0] - 4900.0).abs() < 0.1 && (at[1] - 900.0).abs() < 0.1);
            let stream = WorldStream::new(picked.clone(), SessionConfig::default());
            NativeGridDriver::open(site, Default::default(), &picked, true, &stream.shared)
                .unwrap();
            let s = stream.shared.lock().unwrap();
            assert_eq!(s.lean.as_ref().unwrap().1.blocks().len(), 2);
        }
        app.insert_resource(driver);
        // Until the session is there (connected to its server).
        let start = std::time::Instant::now();
        while !app.world().contains_resource::<Session>() {
            assert!(start.elapsed().as_secs() < 20, "the ride never started");
            app.update();
        }
        {
            let s = app.world().resource::<WorldStream>();
            let r = s.resident.as_ref().unwrap();
            assert!(
                r.len() < r.tile_count() / 2,
                "connected with {} of {} tiles",
                r.len(),
                r.tile_count()
            );
            assert!(r.is_resident(ocw_world::TileKey { x: 0, z: 0 }));
            assert!(!r.is_resident(ocw_world::TileKey { x: 4, z: 1 }));
            assert_eq!(s.lean_blocks(), Some((1, 2)), "only the start's block");
            let net = s.road_network().unwrap();
            assert_eq!(
                net.fingerprint(),
                whole_fp,
                "the whole graph's, for the server"
            );
            assert_eq!(net.graph().edges.len(), 1, "the spur is in the other block");
            let p = &s.shared.lock().unwrap().progress;
            assert!(p.tiles_wanted > 0 && p.tiles_done >= p.tiles_wanted);
        }
        let first = {
            let s = app.world().resource::<WorldStream>();
            std::sync::Arc::downgrade(&s.road_network().unwrap().shared_graph())
        };
        // The next block (within reach of the rider): fetched, checked,
        // joined; the ride takes the grown network.
        let start = std::time::Instant::now();
        while app.world().resource::<WorldStream>().lean_blocks() != Some((2, 2)) {
            assert!(start.elapsed().as_secs() < 20, "the next block never came");
            app.update();
        }
        // The graph it left goes (until 2026-12-23 the opened grid kept it
        // for the whole ride, spec 10G *Where a phone's memory goes*).
        let start = std::time::Instant::now();
        while first.strong_count() > 0 {
            assert!(
                start.elapsed().as_secs() < 20,
                "the first road graph stays: {} hold it",
                first.strong_count()
            );
            app.update();
        }
        // The world's own graph – the map draws its roads – grew too.
        let set = &app
            .world()
            .resource::<ocw_render::package::PackageWorld>()
            .set;
        assert_eq!(set.graph().map(|g| g.edges.len()), Some(3));
        let s = app.world().resource::<WorldStream>();
        let net = s.road_network().unwrap().clone();
        // The road cut at the block line (two pieces) and the spur.
        assert_eq!(net.graph().edges.len(), 3);
        assert_eq!(net.fingerprint(), whole_fp);
        let session = &app.world().resource::<Session>().0;
        assert_eq!(
            session.client.free_network().map(|n| n.graph().edges.len()),
            Some(3)
        );
        let crate::session::ServerLink::Local(server) = &session.server else {
            panic!("the page's own server");
        };
        assert_eq!(
            server
                .server()
                .session()
                .network()
                .map(|n| n.graph().edges.len()),
            Some(3)
        );
    }

    fn run_for(app: &mut App, ms: u64) {
        let start = std::time::Instant::now();
        while start.elapsed() < std::time::Duration::from_millis(ms) {
            app.update();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// Worlds over HTTP, headless: the package streams in, the ride
    /// starts on its route once the first tiles are there, a teleport
    /// brings new tiles and drops the far ones (memory budget), and the
    /// second load comes from the cache.
    #[test]
    fn a_streamed_world_loads_rides_and_streams_tiles() {
        use crate::world::WorldStream;
        let store = std::sync::Arc::new(ocw_worldstore::stream::MemoryStore::default());
        let mut app = world_app(store.clone());
        app.update();
        // Before the world is there the commands say so.
        app.world_mut()
            .resource_mut::<ConsoleState>()
            .queue("sim.power 300");
        run_for(&mut app, 300);
        assert!(
            app.world().contains_resource::<Session>(),
            "the ride started"
        );
        // The page log's stages of the load, each with the memory (10G;
        // other tests load worlds too, so only their presence is checked).
        let stages = crate::world::stages();
        for want in [
            "world load: base: ",
            "world load: base: section GRPH (",
            "world load: base decoded",
            "world load: ride prepared: route Vaduz–Malbun",
            "world load: first tiles here (",
            "world load: session started",
            "world load: scene rebuilt: riding",
        ] {
            assert!(
                stages
                    .iter()
                    .any(|l| l.starts_with(want) && l.contains(" MB (peak ")),
                "no {want:?} in {stages:?}"
            );
        }
        let pw = app.world().resource::<ocw_render::package::PackageWorld>();
        assert!(
            pw.home().traffic.is_none(),
            "no road traffic in the browser"
        );
        // The ride starts with the ring around tile 0,0 and the corridor
        // of the route's first 5 km (spec 4.7.4 Q6 (b)): the whole 5 × 2
        // package here.
        assert_eq!(pw.home().tiles.len(), 10);
        assert!(pw.home().graph.is_some());
        assert!(app.world().resource::<RideView>().free_ride);
        {
            let s = app.world().resource::<WorldStream>();
            assert!(s.started);
            assert_eq!(s.identity.as_deref(), Some("test/strip@2"));
            let p = &s.shared.lock().unwrap().progress;
            assert_eq!(p.stats.cache_bytes, 0);
            assert!(p.stats.network_bytes > 0);
            assert!(p.first_tiles_ms.is_some());
        }
        run_for(&mut app, 500);
        let session = &app.world().resource::<Session>().0;
        assert!(session.client.state().distance > 0.5, "it rides");
        assert!(app.world().resource::<RideView>().route_status.is_some());
        // Teleport 3.5 km along the route (x ≈ 3600, tile 3): tile 4 is
        // there. Nothing is dropped: the road ahead (at least 5 km, spec
        // 4.7.4 *Prefetch*) turns at the strip's end and comes back over
        // the whole 5 km strip, so every tile stays (the drop itself is
        // tested in `ResidentTiles`).
        app.world_mut()
            .resource_mut::<ConsoleState>()
            .queue("teleport 3.5");
        run_for(&mut app, 1500);
        {
            let s = app.world().resource::<WorldStream>();
            let r = s.resident.as_ref().unwrap();
            assert!(r.is_resident(ocw_world::TileKey { x: 4, z: 0 }));
            assert!(
                r.is_resident(ocw_world::TileKey { x: 0, z: 0 }),
                "the road back"
            );
            assert!(r.peak_bytes() >= r.resident_bytes());
        }
        let home = app
            .world()
            .resource::<ocw_render::package::PackageWorld>()
            .home()
            .clone();
        assert!(home.tiles.contains_key(&ocw_world::TileKey { x: 4, z: 0 }));
        app.world_mut()
            .resource_mut::<ConsoleState>()
            .queue("world.info");
        app.update();
        // The second visit: base and tiles from the cache.
        let mut again = world_app(store);
        run_for(&mut again, 300);
        assert!(again.world().contains_resource::<Session>());
        let s = again.world().resource::<WorldStream>();
        let p = &s.shared.lock().unwrap().progress;
        assert_eq!(p.stats.network_bytes, 0, "{p:?}");
        assert!(p.stats.cache_chunks > 0);
    }

    /// Regression (the review of the report of 2026-12-27): the files site
    /// answered the tile under the rider with 503, the ride began all the
    /// same, and the rider sat in the coarse ground without a word. Now the
    /// loading screen stays and says so while the tile is asked for again;
    /// after `FIRST_GROUND_WAIT_S` the ride begins, the HUD says what is
    /// missing, and the line goes when the tile comes. A tile that is not
    /// there at all (404) is not waited for, and takes no other tile of its
    /// batch with it.
    #[test]
    fn the_start_waits_for_the_ground_under_the_rider() {
        use crate::world::{NO_GROUND_AT_ALL_NOTE, NO_GROUND_NOTE, WorldStream};
        use bevy::time::TimeUpdateStrategy;
        use ocw_worldstore::stream::schedule::FIRST_GROUND_WAIT_S;
        let own = ocw_world::TileKey { x: 0, z: 0 };
        // The file and the place in it of the tile under the start.
        let place = || {
            let url = "worlds/test/strip/2/strip.ocwpkg";
            let site = crate::world::tests::server();
            let m: serde_json::Value =
                serde_json::from_slice(&site.files["worlds/test/strip/2/manifest.json"]).unwrap();
            let chunk = m["signed"]["files"][0]["chunks"]
                .as_array()
                .unwrap_or_else(|| panic!("{m}"))
                .iter()
                .find(|c| c["name"] == "tile 0,0")
                .unwrap()["offset"]
                .as_u64()
                .unwrap();
            (site, url, chunk + 1)
        };
        let run = |status: u16, times: u32| {
            let (site, url, at) = place();
            let refuse = site.refuse.clone();
            let mut app = world_app_on(site, Default::default());
            app.insert_resource(TimeUpdateStrategy::ManualDuration(
                std::time::Duration::from_millis(50),
            ));
            // The world's base comes, then its tiles are asked for.
            while app.world().resource::<WorldStream>().resident.is_none() {
                app.update();
            }
            refuse
                .lock()
                .unwrap()
                .insert((url.into(), at), (status, times));
            app
        };
        let here = |app: &App| {
            let r = app.world().resource::<WorldStream>().resident.as_ref();
            r.is_some_and(|r| r.is_resident(own))
        };
        // How long the start took (s), and whether the screen said why.
        let start = |app: &mut App| {
            let (mut frames, mut said) = (0, false);
            while !app.world().resource::<WorldStream>().started {
                app.update();
                frames += 1;
                assert!(frames < 2000, "the start hangs");
                let s = app.world().resource::<WorldStream>();
                said |= s.screen.iter().any(|l| l.contains("trying again"));
            }
            (f64::from(frames) * 0.05, said)
        };
        let note = |app: &App| app.world().resource::<RideView>().notice.clone();
        // Away for two tries: the ride begins on its ground.
        let mut app = run(503, 3);
        let (took, said) = start(&mut app);
        assert!(here(&app) && said, "{took} s");
        assert!(took < 15.0, "{took} s");
        // Away for long: it begins at the limit, with the note, and the
        // tile comes in the ride.
        let mut app = run(503, 40);
        let (took, _) = start(&mut app);
        assert!(
            (FIRST_GROUND_WAIT_S..FIRST_GROUND_WAIT_S + 5.0).contains(&took),
            "{took} s"
        );
        assert!(!here(&app));
        let mut frames = 0;
        while note(&app).as_deref() != Some(NO_GROUND_NOTE) {
            app.update();
            frames += 1;
            assert!(frames < 200, "{:?}", note(&app));
        }
        while !here(&app) {
            app.update();
            frames += 1;
            assert!(frames < 2000);
        }
        for _ in 0..60 {
            app.update();
        }
        assert_ne!(note(&app).as_deref(), Some(NO_GROUND_NOTE));
        // Not on the site: no wait for it, the others are there.
        let mut app = run(404, u32::MAX);
        let (took, _) = start(&mut app);
        assert!(took < 5.0, "{took} s");
        let s = app.world().resource::<WorldStream>();
        assert_eq!(s.failed.iter().copied().collect::<Vec<_>>(), [own]);
        assert_eq!(s.resident.as_ref().unwrap().len(), 9);
        for _ in 0..100 {
            app.update();
        }
        assert_eq!(note(&app).as_deref(), Some(NO_GROUND_AT_ALL_NOTE));
    }

    /// A ride in a world starts with the saved `ride.roundabout_exit` (spec
    /// 2.2.1 *Off the roundabout*) as it is when the world is there, not
    /// as it was when the page began to load it.
    #[test]
    fn a_world_ride_starts_with_the_saved_roundabout_exit() {
        use ocw_world::network::ring::RingExit;
        let mut app = world_app(Default::default());
        let mut saved = crate::settings::WebSettings::load(None).0;
        saved.settings.set("ride.roundabout_exit", "first").unwrap();
        app.insert_resource(saved);
        run_for(&mut app, 500);
        let session = &app.world().resource::<Session>().0;
        let crate::session::ServerLink::Local(server) = &session.server else {
            panic!("the page's own server");
        };
        let id = session.client.rider_id().expect("joined");
        assert_eq!(
            server.server().session().roundabout_exit(id),
            Some(RingExit::First)
        );
    }

    /// Touch steering in the browser app (spec §3.2.3): synthetic touches
    /// through Bevy's input (as winit delivers the page's touch pointers)
    /// steer like the arrow keys – a tap +0.5 m, a hold as the held key –
    /// and never end autodrive.
    #[test]
    fn synthetic_touches_steer_like_the_arrow_keys() {
        use bevy::input::touch::{TouchInput, TouchPhase};
        use bevy::time::TimeUpdateStrategy;
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::input::InputPlugin, ConsoleCorePlugin))
            .insert_resource(TimeUpdateStrategy::ManualDuration(
                std::time::Duration::from_millis(20),
            ))
            .insert_resource(Time::<Fixed>::from_hz(f64::from(ocw_core::SIM_TICK_HZ)))
            .insert_resource(RideView::new(ocw_world::Route::test_hills()))
            .add_plugins(WebSessionPlugin {
                config: SessionConfig::default(),
            })
            .add_plugins(crate::ui::WebUiPlugin::default());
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
        let line = |app: &App| {
            app.world()
                .resource::<Session>()
                .0
                .client
                .line_target()
                .unwrap_or(0.0)
        };
        app.world_mut()
            .resource_mut::<Session>()
            .0
            .client
            .steer_to(0.0);
        let touch = |app: &mut App, phase, x: f32| {
            app.world_mut().write_message(TouchInput {
                phase,
                position: Vec2::new(x, 500.0),
                window: Entity::PLACEHOLDER,
                force: None,
                id: 1,
            });
        };
        // A tap on the right half.
        touch(&mut app, TouchPhase::Started, 1100.0);
        app.update();
        touch(&mut app, TouchPhase::Ended, 1100.0);
        app.update();
        let tapped = line(&app);
        assert!((tapped - 0.5).abs() < 1e-6, "{tapped}");
        // Held on the left for 20 frames (longer than a tap) = ← held for 20 frames.
        touch(&mut app, TouchPhase::Started, 150.0);
        for _ in 0..20 {
            app.update();
        }
        touch(&mut app, TouchPhase::Ended, 150.0);
        app.update();
        let by_touch = tapped - line(&app);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::ArrowLeft);
        for _ in 0..20 {
            app.update();
        }
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .release(KeyCode::ArrowLeft);
        app.update();
        let by_key = tapped - by_touch - line(&app);
        assert!((by_touch - by_key).abs() < 1e-6, "{by_touch} vs {by_key}");
        assert!((by_touch - 0.8).abs() < 1e-6, "{by_touch}");
        let s = &app.world().resource::<Session>().0;
        assert!(s.client.autodrive());
        let json = ocw_ui::touch::state_json(app.world());
        assert!(json.contains("\"active\": true"), "{json}");
        assert!(
            json.contains("\"shown\": false"),
            "the key hid the hints: {json}"
        );

        // The faster / slower zones (spec 3.2.3 *The on-screen controls*;
        // the virtual trainer): a tap at the top of the screen is ↑
        // (25 W), at the bottom 10 W less and, with no power left, a stop
        // – through this app's power keys, as in the other app.
        let tap_at = |app: &mut App, y: f32| {
            for phase in [TouchPhase::Started, TouchPhase::Ended] {
                app.world_mut().write_message(TouchInput {
                    phase,
                    position: Vec2::new(640.0, y),
                    window: Entity::PLACEHOLDER,
                    force: None,
                    id: 7,
                });
                app.update();
            }
            // The power is sent at most every 0.1 s.
            for _ in 0..8 {
                app.update();
            }
        };
        let client = |app: &App| app.world().resource::<Session>().0.client.clone_power();
        assert!(
            app.world().resource::<Session>().0.client.virtual_device(),
            "the browser's virtual trainer"
        );
        tap_at(&mut app, 100.0);
        assert_eq!(client(&app), (25.0, false));
        tap_at(&mut app, 650.0);
        assert_eq!(client(&app), (15.0, false));
        tap_at(&mut app, 650.0);
        tap_at(&mut app, 650.0);
        assert_eq!(client(&app), (0.0, false));
        tap_at(&mut app, 650.0);
        assert_eq!(
            client(&app),
            (0.0, false),
            "no extra power left: still no brake (2026-12-12)"
        );
        tap_at(&mut app, 100.0);
        assert_eq!(client(&app), (25.0, false), "the top adds again");
        assert!(
            (line(&app) - (tapped - 2.0 * by_touch)).abs() < 1e-6,
            "no zone steered"
        );
    }

    /// The page's ride begins with its first picture (spec 3.2.8 stage 10):
    /// however long the loading screen stands, the clock is at 0 and the
    /// rider at the start then – on the test server's page it was 12 s and
    /// 23 km/h downhill.
    #[test]
    fn the_ride_begins_when_the_loading_screen_goes() {
        use bevy::time::TimeUpdateStrategy;
        use ocw_ui::start_cover::{CoverFor, StartCover};
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::input::InputPlugin, ConsoleCorePlugin))
            .insert_resource(TimeUpdateStrategy::ManualDuration(
                std::time::Duration::from_millis(20),
            ))
            .insert_resource(Time::<Fixed>::from_hz(f64::from(ocw_core::SIM_TICK_HZ)))
            .insert_resource(RideView::new(ocw_world::Route::test_hills()))
            .insert_resource(StartCover::new(CoverFor::Ride))
            // The ground round the rider is not drawn yet.
            .insert_resource(ocw_render::package::GroundMissing(true))
            .add_plugins(WebSessionPlugin {
                config: SessionConfig {
                    waits: true,
                    ..SessionConfig::default()
                },
            })
            .add_plugins(crate::ui::WebUiPlugin::default());
        let now = |app: &App| {
            let v = app.world().resource::<RideView>();
            let c = &app.world().resource::<Session>().0.client;
            (v.elapsed_s, c.state().distance, c.state().speed)
        };
        for _ in 0..600 {
            app.update();
        }
        let c = &app.world().resource::<Session>().0.client;
        assert!(c.rider_id().is_some(), "joined behind the picture");
        // (Riders are placed one behind the other.)
        let start = now(&app).1;
        assert!(start <= 5.0, "at the start: {start} m");
        assert_eq!(now(&app), (0.0, start, 0.0), "12 s behind the picture");
        app.world_mut()
            .resource_mut::<ocw_render::package::GroundMissing>()
            .0 = false;
        for _ in 0..600 {
            app.update();
            if !app.world().resource::<StartCover>().covered() {
                break;
            }
        }
        assert!(!app.world().resource::<StartCover>().covered());
        let (t, s, _) = now(&app);
        assert!(
            t < 0.1 && s < start + 0.1,
            "the first picture: {t} s, {s} m"
        );
        for _ in 0..500 {
            app.update();
        }
        let (t, s, v) = now(&app);
        assert!((9.5..10.2).contains(&t), "{t} s after 10 s");
        assert!(s > start + 5.0 && v > 1.0, "{s} m, {v} m/s");
    }
}
