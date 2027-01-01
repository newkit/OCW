//! The browser app's UI (spec §14 Phase 10, B6: UI parity): the same
//! menus, settings pages, time and weather machines, events, collisions,
//! rider list and unicorn mode (Phase 13 G5, [`crate::god`]) as the desktop (`ocw_ui`, over the session's client
//! through `ocw_ui::RideAccess`), with the browser's own pages through
//! [`ocw_ui::menu::MenuHooks`] – the world of the page and the bundled
//! workouts – and its captures as downloads instead of files:
//!
//! - **photos** (spec §2.11 Q3): screenshots (`screenshot`, Captures →
//!   Screenshot: the renderer's JPEG with the time in EXIF,
//!   `ocw_render::stamp`, named `OCW-2026-11-14_19-20-05.jpg`) and the ride
//!   photographer's photos (`OCW-<time>-photo-N.jpg`, EXIF time and GPS)
//!   go through [`PhotoSaver`]: into the day's folder (`YYYY-MM-DD/`) of
//!   the activities folder the rider chose – the one folder for
//!   everything (spec §2.8.1, v4.82; Captures → Activities folder,
//!   `activities.folder choose`: the File System
//!   Access API's picker starting in Pictures, an `OCW` folder made in
//!   the chosen one, the handle kept in IndexedDB, the permission asked
//!   again with the next key or click after a reload), else as downloads;
//!   the HUD previews each for 3 s with where it went,
//! - **video** (`video start|stop|toggle`, Captures → Video): the page's
//!   `MediaRecorder` on the canvas (WebM, with the game sound when it
//!   plays), named the same way; the HUD shows REC as on the desktop,
//! - **the ride's FIT file** (`ride.save`, Captures → Download this ride):
//!   the shared recording (`ocw_client::recording`), `ocw-ride-<start>.fit`,
//!   and its GPX file beside it (`ocw_client::ride_gpx`, setting `recording.gpx`),
//! - **the simple Strava upload** (spec §2.8.1 *Simple upload*; a ride's
//!   page in the training history, `strava.upload-manual N`): the ride's
//!   FIT file as a download under its recognisable name
//!   (`ocw_client::strava::upload_name`) and Strava's upload page in a new
//!   tab ([`Tabs`]), with the steps on the ride's page and in the HUD.
//!
//! The downloads go through [`Downloads`]: the page's `window.ocwDownload`
//! in the browser, a list in the tests.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use bevy::prelude::*;
use clap::{Arg, Command};
use ocw_client::menu::pages::{self as sub, Row, WorldHome};
use ocw_client::recording::{LapKey, RideRecorder, download_name, observe_client, starts_lap};
use ocw_render::RideView;
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, Permission};
use ocw_render::stamp::{MediaNow, ShotSink, capture_name};
use ocw_ui::menu::MenuHooks;

use crate::plugin::Session;

/// Where the browser's photos and screenshots go (spec §2.8.1, v4.82: one
/// folder for everything): (file name, MIME type, bytes) → where they
/// went, for the HUD's preview ("Saved to OCW/2026-11-18", "Downloaded
/// OCW-….jpg").
#[derive(Resource, Clone)]
pub struct PhotoSaver(pub Arc<PhotoSaveFn>);

/// What [`PhotoSaver`] calls.
pub type PhotoSaveFn = dyn Fn(&str, &str, Vec<u8>) -> String + Send + Sync;

/// `YYYY-MM-DD/name`: a loose photo's or screenshot's path in the
/// activities folder (the day's folder, local date).
pub fn day_path(unix_s: i64, offset_s: i32, name: &str) -> String {
    let (date, _) = ocw_client::activities::local_date_time(unix_s, offset_s);
    format!("{date}/{name}")
}

impl PhotoSaver {
    /// Through the activities folder (`a`): into the day's folder there,
    /// else a download named `name`.
    pub fn over(a: crate::strava::ActivitySaver) -> Self {
        Self(Arc::new(move |name, mime, bytes| {
            let unix_s = unix_now();
            let path = day_path(unix_s, ocw_render::media::local_offset_s(unix_s), name);
            crate::strava::went(&(a.save)(&path, mime, bytes), &path)
        }))
    }
}

/// The ride photographer's photo in the browser (spec §2.11 Q3): a JPEG
/// with EXIF time and GPS, `OCW-<time>-photo-N.jpg`, through the
/// [`PhotoSaver`] (encoded here on the page's thread).
fn save_ride_photo(
    world: &mut World,
    t: &ocw_client::photographer::Taken,
    image: Image,
) -> Option<String> {
    let saver = world.get_resource::<PhotoSaver>()?.clone();
    let now = world
        .get_resource::<MediaNow>()
        .map(|m| m.0)
        .unwrap_or_default();
    let software = ocw_render::media::software(
        world
            .get_resource::<ocw_render::hud::VersionLabel>()
            .map_or("", |l| l.0.as_str()),
    );
    let gps = ocw_ui::client(world)
        .and_then(|c| c.geo_projection())
        .map(|proj| {
            let (lat, lon) = proj.unproject([t.pose.eye[0], t.pose.eye[2]]);
            ocw_render::media::GpsPosition {
                lat,
                lon,
                height_m: t.pose.eye[1],
            }
        });
    let rgb = match image.try_into_dynamic() {
        Ok(i) => i.to_rgb8(),
        Err(e) => {
            error!("ride photo: cannot convert the image: {e}");
            return None;
        }
    };
    // The photo wall (spec 14 Phase 4, 4P W-P4): its thumbnail and sidecar
    // kept in IndexedDB, and on this page's wall at once.
    {
        let (yaw, pitch) = t.pose.yaw_pitch();
        let view = world.get_resource::<RideView>();
        let meta = ocw_client::photographer::PhotoMeta {
            n: t.n,
            file: String::new(),
            path: None,
            time_unix_s: now.unix_s,
            time: now.iso_local(),
            ride_s: t.ride_s,
            ride: ocw_render::stamp::stamp_of(&now),
            world: world
                .get_resource::<crate::world::WorldStream>()
                .and_then(|s| s.identity.clone())
                .unwrap_or_default(),
            route: view.map(|v| v.course_name().to_owned()).unwrap_or_default(),
            lat: gps.map(|g| g.lat),
            lon: gps.map(|g| g.lon),
            height_m: t.pose.eye[1],
            heading_deg: yaw.to_degrees().rem_euclid(360.0),
            pitch_deg: pitch.to_degrees(),
            score: t.score.into(),
            camera: ocw_client::photographer::CameraMeta::of(&t.pose),
            riders_in_frame: view.map_or(0, ocw_client::photographer::riders_in_frame_of),
            sun_deg: view.and_then(ocw_client::photographer::sun_deg_of),
        };
        crate::photo_wall::keep(&meta, &rgb);
        crate::photo_wall::add_taken(world, meta, &rgb);
    }
    let jpg = ocw_render::media::encode_jpeg(
        rgb.as_raw(),
        rgb.width(),
        rgb.height(),
        92,
        ocw_render::media::exif_tiff_gps(&now, &software, gps),
    )
    .map_err(|e| error!("ride photo: {e}"))
    .ok()?;
    // While a Strava recording runs: into its own folder (spec §2.8.1
    // *Where an S recording is written*), once.
    if let Some(path) = crate::strava::photo_path(world) {
        let a = world.resource::<crate::strava::ActivitySaver>().clone();
        info!(file = %path, bytes = jpg.len(), "ride photo of the Strava recording");
        let answer = (a.save)(&path, "image/jpeg", jpg);
        return Some(crate::strava::went(&answer, &path));
    }
    let name = format!(
        "OCW-{}-photo-{}.jpg",
        ocw_render::stamp::stamp_of(&now),
        t.n
    );
    info!(file = %name, bytes = jpg.len(), "ride photo");
    Some((saver.0)(&name, "image/jpeg", jpg))
}

/// Where downloads go: (file name, MIME type, bytes).
#[derive(Resource, Clone)]
pub struct Downloads(pub Arc<DownloadFn>);

/// What [`Downloads`] calls: (file name, MIME type, bytes).
pub type DownloadFn = dyn Fn(&str, &str, Vec<u8>) + Send + Sync;

/// The downloads of a test (name, MIME type, bytes).
pub type DownloadLog = Arc<Mutex<Vec<(String, String, Vec<u8>)>>>;

impl Downloads {
    /// Downloads that are kept in `log` (the tests).
    pub fn logged(log: DownloadLog) -> Self {
        Self(Arc::new(move |name, mime, bytes| {
            log.lock()
                .expect("not poisoned")
                .push((name.into(), mime.into(), bytes));
        }))
    }

    fn page() -> Self {
        #[cfg(target_arch = "wasm32")]
        return Self(Arc::new(|name, mime, bytes| {
            crate::browser::download(name, mime, &bytes)
        }));
        #[cfg(not(target_arch = "wasm32"))]
        Self(Arc::new(|name, _, bytes| {
            info!("download {name}: {} bytes (no page)", bytes.len());
        }))
    }
}

/// Opens a page in a new tab (the page's `window.open`; a list in the
/// tests). `Err`: the browser blocked it.
#[derive(Resource, Clone)]
pub struct Tabs(pub Arc<TabFn>);

/// What [`Tabs`] calls with the URL.
pub type TabFn = dyn Fn(&str) -> Result<(), String> + Send + Sync;

impl Tabs {
    /// Tabs that are kept in `log` (the tests).
    pub fn logged(log: Arc<Mutex<Vec<String>>>) -> Self {
        Self(Arc::new(move |url| {
            log.lock().expect("not poisoned").push(url.into());
            Ok(())
        }))
    }

    fn page() -> Self {
        #[cfg(target_arch = "wasm32")]
        return Self(Arc::new(crate::browser::open_tab));
        #[cfg(not(target_arch = "wasm32"))]
        Self(Arc::new(|url| {
            info!("open {url} (no page)");
            Ok(())
        }))
    }
}

/// The HUD's Strava notice in the browser (S: the desktop app; the
/// upload's steps) and until when it shows (game time).
#[derive(Resource, Default)]
pub struct StravaNotice(pub Option<(String, f64)>);

/// The simple Strava upload of a history ride in the browser: its
/// Strava recordings (S … S, kept for this page's rides; whole rides
/// never go to Strava, spec 2.8.1 Q6) downloaded under their names,
/// Strava's upload page in a new tab, the steps (the menu shows them on
/// the ride's page, the HUD too).
fn web_upload(world: &mut World, ride: &ocw_client::history::RideEntry) -> Result<String, String> {
    let recs = crate::strava::recordings_of(world, ride);
    if recs.is_empty() {
        return Err(
            "this ride has no Strava recording on this page – whole rides never go to Strava; press S while riding to record one (older recordings are in your activities folder or downloads)"
                .into(),
        );
    }
    let downloads = world.resource::<Downloads>().clone();
    let names: Vec<String> = recs.iter().map(|r| r.name.clone()).collect();
    for r in recs {
        (downloads.0)(&r.name, "application/vnd.ant.fit", r.fit);
    }
    let tabs = world.resource::<Tabs>().clone();
    let mut steps = ocw_client::strava::upload_steps(&names, false, false, None);
    if let Err(e) = (tabs.0)(ocw_client::strava::UPLOAD_PAGE) {
        warn!("Strava's upload page: {e}");
        steps = format!(
            "Open {} in a new tab (the browser blocked it): sign in, choose the file {} (just downloaded), then Upload.",
            ocw_client::strava::UPLOAD_PAGE,
            names[0]
        );
    }
    let now = world
        .get_resource::<Time>()
        .map_or(0.0, |t| t.elapsed_secs_f64());
    world.resource_mut::<StravaNotice>().0 =
        Some((steps.clone(), now + ocw_client::strava::UPLOAD_NOTICE_S));
    Ok(steps)
}

/// The history's refresh in the browser: the FIT files of this page and
/// those kept in OPFS can be exported (spec 14 Phase 7, 7A;
/// `crate::fitstore`), the note where they are kept only for the page;
/// the Strava recordings of each ride (spec 2.8.1 Q6).
pub(crate) fn web_refresh(world: &mut World) {
    let exportable = crate::fitstore::exportable(world);
    let note = world
        .get_resource::<crate::fitstore::FitKeeper>()
        .and_then(|k| crate::fitstore::note(&k.keeping));
    let recordings = crate::strava::recordings_by_ride(world);
    if let Some(mut h) = world.get_resource_mut::<ocw_ui::history::TrainingHistory>() {
        h.exportable = exportable;
        h.kept_note = note;
        h.recordings = recordings;
    }
}

/// The training history's hooks in the browser: the history in the page's
/// localStorage (spec 14 Phase 7); a ride's FIT file kept in OPFS, else
/// for this page's session (`crate::fitstore`, 7A).
pub(crate) fn history_hooks() -> ocw_ui::history::HistoryHooks {
    ocw_ui::history::HistoryHooks {
        store: |_, _| crate::settings::history_store(),
        rider: |_| ocw_client::riders::Rider::default().name,
        export: |world, ride, _| crate::fitstore::export(world, ride),
        import: None,
        refresh: web_refresh,
        // The simple Strava upload (spec §2.8.1); the mark is kept in
        // the history only (no API sync in the browser).
        upload: Some(web_upload),
        marked: None,
        // Deleting a ride: its FIT file in OPFS too.
        delete: Some(crate::fitstore::delete),
    }
}

/// The ride's recording for the FIT download (every ride, spec 3.2.4a;
/// off only for the workshop-only page).
#[derive(Resource)]
pub struct WebRecording {
    pub recorder: RideRecorder,
    pub enabled: bool,
    last_lap: LapKey,
    /// Per record: its power was virtual (the account's ride summary
    /// counts no power then, spec 14 Phase 4, 4O).
    pub virtual_s: Vec<bool>,
}

impl WebRecording {
    pub(crate) fn new(enabled: bool) -> Self {
        Self {
            recorder: RideRecorder::new("Open Cycling World"),
            enabled,
            last_lap: LapKey::default(),
            virtual_s: Vec::new(),
        }
    }
}

/// A video being recorded: its name and when it started (game time).
#[derive(Resource, Default)]
pub struct Video(pub Option<(String, f64)>);

pub struct WebUiPlugin {
    /// Record the ride (every ride; off for the workshop-only page).
    pub record: bool,
}

impl Default for WebUiPlugin {
    fn default() -> Self {
        Self { record: true }
    }
}

impl Plugin for WebUiPlugin {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<crate::routes::WebRoutesPlugin>() {
            app.add_plugins(crate::routes::WebRoutesPlugin);
        }
        // World → Change world's streamed worlds (spec 3.2.1), as on the
        // desktop; the page's source comes from `start` (tests insert
        // their own).
        if !app.is_plugin_added::<ocw_ui::world_list::WorldListPlugin>() {
            app.add_plugins(ocw_ui::world_list::WorldListPlugin);
        }
        app.insert_resource(MenuHooks {
            rows: web_rows,
            ..MenuHooks::default()
        })
        // The training history in the page's localStorage (spec §14
        // Phase 7); a ride's FIT file in OPFS (7A).
        .insert_resource(history_hooks())
        .add_plugins((
            ocw_ui::menu::MenuPlugin,
            ocw_ui::weather::WeatherPlugin,
            ocw_ui::timemachine::TimeMachinePlugin,
            ocw_ui::riders_page::RidersPagePlugin,
            (
                ocw_ui::collisions::CollisionsPlugin,
                // `ride.roundabout_exit` (spec 2.2.1).
                ocw_ui::roundabout::RoundaboutPlugin,
            ),
            // Aircraft and UFOs (spec 14 Phase 18; road traffic is the
            // desktop's only, Q9).
            ocw_ui::traffic::TrafficPlugin,
            ocw_ui::events::EventsPlugin,
            // The rider status signs (spec §2.6), as on the desktop.
            ocw_ui::status::StatusPlugin,
            // `hr.test`: a test heart rate for the HUD's heart, as on the
            // desktop.
            ocw_ui::hr_test::HrTestPlugin,
            // `display.quality`, `quality` and `gpu` (B7).
            ocw_ui::quality::QualityPlugin,
            // Unicorn mode (spec §14 Phase 13 G5) with the page's Pointer
            // Lock and `window.ocw.god()`.
            crate::god::WebGodPlugin,
            // Touch steering (spec §3.2.3), as on the desktop.
            ocw_ui::touch::TouchSteerPlugin,
        ));
        // The page's text bar raises the phone's keyboard for the menu's
        // text fields (spec 3.2.1 *Text fields*): a touch opens no letter
        // grid here.
        app.world_mut()
            .resource_mut::<ocw_ui::text_entry::TextEntry>()
            .phone_keyboard = true;
        // The ride photographer (spec §2.11): as on the desktop – its own
        // photos go to the photos folder or downloads (Q3, v4.73); the
        // other riders' photographers, drones and flashes are drawn and
        // heard (Q2, v4.38).
        // A steering plate (spec 3.4.3), as on the desktop.
        app.add_plugins(ocw_ui::steering::SteeringPlugin);
        // The region picker's globe (spec 4.7.4 R-3), as on the desktop.
        app.add_plugins(ocw_ui::globe::GlobePlugin);
        // The far view's loader (spec 4.7.4 S-3b), as on the desktop.
        app.add_plugins(ocw_ui::far_view::FarViewPlugin);
        app.add_plugins(crate::photo_wall::WebPhotoWallPlugin);
        app.add_plugins(ocw_ui::photographer::PhotographerPlugin { scale: 1.0 })
            .insert_resource(ocw_ui::photographer::PhotographerHooks {
                save: save_ride_photo,
                sound: |world, msg| {
                    if let Some(mut a) = world.get_resource_mut::<crate::audio::WebAudio>() {
                        a.apply(vec![msg]);
                    }
                },
            });
        if !app.world().contains_resource::<Downloads>() {
            app.insert_resource(Downloads::page());
        }
        if !app.world().contains_resource::<Tabs>() {
            app.insert_resource(Tabs::page());
        }
        app.init_resource::<StravaNotice>();
        // The rides' FIT files in OPFS, else in the page's memory (7A).
        if !app
            .world()
            .contains_resource::<crate::fitstore::FitKeeper>()
        {
            app.insert_resource(crate::fitstore::FitKeeper::new(fit_backend()));
        }
        app.add_systems(Update, crate::fitstore::apply_fits);
        // The Strava recording (S, spec §2.8.1): its FIT file and photos
        // in its own folder of the activities folder, or downloads.
        crate::strava::build(app);
        // The safe-area insets and full screen (spec §3.2.3 TS4).
        crate::screen::build(app);
        // Haptics (spec 3.2.3 TS6): the touch system's pulses through
        // `navigator.vibrate` where the browser has it.
        app.add_systems(Update, play_haptics.after(ocw_ui::RideViewSet));
        if !app.world().contains_resource::<PhotoSaver>() {
            let a = app
                .world()
                .resource::<crate::strava::ActivitySaver>()
                .clone();
            app.insert_resource(PhotoSaver::over(a));
        }
        let saver = app.world().resource::<PhotoSaver>().clone();
        app.insert_resource(ShotSink(Arc::new(move |name, bytes| {
            let mime = if name.ends_with(".png") {
                "image/png"
            } else {
                "image/jpeg"
            };
            (saver.0)(name, mime, bytes)
        })))
        .insert_resource(WebRecording::new(self.record))
        .init_resource::<Video>()
        .add_systems(
            Update,
            (record, show_video, audio_devices).after(ocw_ui::RideViewSet),
        )
        .add_systems(
            Last,
            (
                publish,
                publish_console,
                publish_steer,
                publish_map,
                publish_hud_layout,
                publish_echo,
                publish_workshop,
                publish_picture_light,
            ),
        );
        // The trusted world keys in the page's localStorage (spec §4.7
        // *User keys*); the built-in roots cannot be added.
        // (Always: the menu plugin above put an empty default there.)
        {
            let mut builtin = ocw_worldstore::trust::TrustConfig {
                dev_roots: true,
                ..Default::default()
            }
            .builtin_store()
            .unwrap_or_default();
            builtin.roots.extend(ocw_worldstore::trust::preview_roots());
            app.insert_resource(ocw_ui::trust::TrustedKeys::load(
                crate::settings::trusted_keys_store(),
                builtin,
            ));
        }
        // Ride → Join (spec §3.2.1): the recent servers in localStorage;
        // joining starts the page again on the shared ride (WebTransport).
        app.insert_resource(ocw_ui::join::JoinUi::load(crate::settings::joins_store()))
            .insert_resource(ocw_ui::join::JoinHooks {
                connect: web_connect,
                cancel: |_| {},
                leave: web_leave,
                paste: |_| crate::PASTED.lock().expect("not poisoned").take(),
                // `join public`: the page rides together (?together=1).
                public: |_, _| {
                    open_page(&crate::public_query(&page_query()))?;
                    Ok("riding together on the public server: the page starts again".into())
                },
            })
            .add_systems(Update, ride_mode);
        register_commands(app);
    }
}

/// Plays the touch system's haptic pulses (spec 3.2.3 *Haptics*): one
/// `navigator.vibrate` per pulse on the page (guarded: nothing where the
/// browser has no Vibration API); natively (the tests) they are only read.
fn play_haptics(mut pulses: MessageReader<ocw_ui::touch::HapticPulse>) {
    for p in pulses.read() {
        #[cfg(target_arch = "wasm32")]
        crate::browser::vibrate(p.ms);
        #[cfg(not(target_arch = "wasm32"))]
        let _ = p;
    }
}

/// The page's FIT store: OPFS where the browser has it (spec 14 Phase 7,
/// 7A), else none (the fallback; natively too).
fn fit_backend() -> Option<Box<dyn crate::fitstore::FitBackend>> {
    #[cfg(target_arch = "wasm32")]
    return crate::browser::OpfsFits::new()
        .map(|b| Box::new(b) as Box<dyn crate::fitstore::FitBackend>);
    #[cfg(not(target_arch = "wasm32"))]
    None
}

/// The page's query now (empty natively).
pub(crate) fn page_query() -> String {
    #[cfg(target_arch = "wasm32")]
    return web_sys::window()
        .and_then(|w| w.location().search().ok())
        .unwrap_or_default();
    #[cfg(not(target_arch = "wasm32"))]
    String::new()
}

/// Opens the page with `query` (the ride starts again with it).
pub(crate) fn open_page(query: &str) -> Result<(), String> {
    #[cfg(target_arch = "wasm32")]
    {
        let l = web_sys::window().ok_or("no window")?.location();
        let path = l.pathname().unwrap_or_default();
        l.assign(&format!("{path}{query}"))
            .map_err(|_| "the page cannot be opened".to_string())
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = query;
        Ok(())
    }
}

/// The page that joins (the remembered list first: the page starts again).
fn web_connect(world: &mut World, link: ocw_protocol::join::JoinLink) -> Result<String, String> {
    let query = crate::join_query(&page_query(), &link.to_link())?;
    world.resource_mut::<ocw_ui::join::JoinUi>().remember(
        &link,
        link.world
            .as_deref()
            .or(link.route.as_deref())
            .unwrap_or(""),
    );
    info!(query = %query, "joining: the page starts again on the shared ride");
    open_page(&query)?;
    Ok(format!(
        "joining {}: the page starts again on the shared ride",
        link.server_spec()
    ))
}

fn web_leave(world: &mut World) -> Result<String, String> {
    let remote = world
        .get_resource::<crate::plugin::Session>()
        .is_some_and(|s| s.0.is_remote());
    if !remote {
        return Err("not in a shared ride".into());
    }
    open_page(&crate::leave_query(&page_query()))?;
    Ok("leaving the shared ride: the page starts again alone".into())
}

/// The Ride page's items: Leave in a shared ride.
fn ride_mode(
    session: Option<Res<crate::plugin::Session>>,
    mut mode: ResMut<ocw_ui::menu::MenuRideMode>,
) {
    use ocw_client::menu::model::RideMode;
    let m = if session
        .as_ref()
        .is_some_and(|s| s.0.is_remote() && s.0.rejoin.flow.active())
    {
        RideMode::Reconnecting
    } else if session.is_some_and(|s| s.0.is_remote()) {
        RideMode::Joined
    } else {
        RideMode::Alone
    };
    if mode.0 != m {
        mode.0 = m;
    }
}

/// The menu as JSON for the page (`window.ocw.menu()`).
static MENU_JSON: Mutex<String> = Mutex::new(String::new());

/// The settings' text values for the page (`window.ocw.setting(key)`).
static SETTINGS_TEXT: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

/// Touch steering's state for the page (`window.ocw.steer()`).
static STEER_JSON: Mutex<String> = Mutex::new(String::new());

/// The touch steering state as JSON (spec §3.2.3: the browser test).
pub fn steer_json() -> String {
    STEER_JSON.lock().expect("not poisoned").clone()
}

fn publish_steer(world: &mut World) {
    *STEER_JSON.lock().expect("not poisoned") = ocw_ui::touch::state_json(world);
}

/// The echo test page's state for the page (`window.ocw.echoTest()`, spec
/// 7.1.14: the browser test reads the levels and the waveform).
static ECHO_JSON: Mutex<String> = Mutex::new(String::new());

pub fn echo_json() -> String {
    ECHO_JSON.lock().expect("not poisoned").clone()
}

fn publish_echo(world: &mut World) {
    if world.contains_resource::<ocw_ui::echo_test::EchoTestState>() {
        *ECHO_JSON.lock().expect("not poisoned") = ocw_ui::echo_test::state_json(world);
    }
}

/// The menu as it shows now, as JSON.
pub fn menu_json() -> String {
    MENU_JSON.lock().expect("not poisoned").clone()
}

/// A setting's value as text ("" if unknown or not loaded yet).
pub fn setting_text(key: &str) -> String {
    SETTINGS_TEXT
        .lock()
        .expect("not poisoned")
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.clone())
        .unwrap_or_default()
}

/// The menu's view as JSON (open, title, status, text, items, focused,
/// hint, dimmed).
pub fn view_json(v: &ocw_render::menu::MenuView) -> String {
    serde_json::json!({
        "open": v.open,
        "title": v.title,
        "status": v.status,
        "text": v.text,
        "items": v.items,
        "focused": v.focused,
        "hint": v.hint,
        "dimmed": v.dimmed,
        "emphasis": v.emphasis,
        "grid": v.grid.as_ref().map(|g| g.columns),
        // The calendar's month and its marked days (spec §14 Phase 9 S9a).
        "calendar": v.calendar.as_ref().map(|c| serde_json::json!({
            "title": c.title,
            "selected": c.days.iter().position(|d| d.selected),
            "bands": c.days.iter().filter(|d| d.band.is_some()).count(),
            "moon": c.days.iter().filter(|d| d.moon.is_some()).count(),
        })),
    })
    .to_string()
}

/// The console and the HUD's GPS line as JSON for the page
/// (`window.ocw.consoleState()`; the browser test's Tab completion and GPS
/// checks, spec 3.40).
static CONSOLE_JSON: Mutex<String> = Mutex::new(String::new());

/// The console's state as JSON: open, the input line, the completion
/// candidates and the selected one, the HUD's GPS line (null: hidden).
pub fn console_json() -> String {
    CONSOLE_JSON.lock().expect("not poisoned").clone()
}

/// The console's JSON (see [`console_json`]).
pub fn console_view_json(
    console: &ocw_render::console::ConsoleState,
    gps: Option<&ocw_render::hud::HudGpsLine>,
) -> String {
    let (candidates, selected) = console.candidates();
    serde_json::json!({
        "open": console.is_open(),
        "input": console.input(),
        "candidates": candidates,
        "selected": selected,
        "gps": gps.and_then(|g| g.0.clone()),
        "log": console.log().iter().rev().take(20).rev().collect::<Vec<_>>(),
    })
    .to_string()
}

fn publish_console(
    console: Option<Res<ocw_render::console::ConsoleState>>,
    gps: Option<Res<ocw_render::hud::HudGpsLine>>,
) {
    let Some(console) = console else { return };
    let changed = console.is_changed() || gps.as_ref().is_some_and(|g| g.is_changed());
    if changed || CONSOLE_JSON.lock().expect("not poisoned").is_empty() {
        *CONSOLE_JSON.lock().expect("not poisoned") = console_view_json(&console, gps.as_deref());
    }
}

/// The workshop's scene as JSON for the page (`window.ocw.workshop()`; 4C
/// *Dressing room*, v7.96 – the browser tests tap the body with it): open,
/// the parts of the bike or the rider that a press opens (label, CSS px), the
/// open page and what it shows, the rider's jersey and pattern.
static WORKSHOP_JSON: Mutex<String> = Mutex::new(String::new());

pub fn workshop_json() -> String {
    WORKSHOP_JSON.lock().expect("not poisoned").clone()
}

pub fn workshop_view_json(v: &ocw_render::workshop::WorkshopView) -> String {
    serde_json::json!({
        "open": v.open,
        "parts": v.parts.iter().map(|p| serde_json::json!({
            "label": p.label,
            "at": p.screen.map(|p| [p.x, p.y]),
        })).collect::<Vec<_>>(),
        // The bikes on the wall and the stand (the user, 2026-12-05: all
        // of them from the first frame).
        "bikes": v.bikes.iter().map(|b| b.profile.id()).collect::<Vec<_>>(),
        "eye_dist": v.eye.distance(v.target),
        "moving": v.moving,
        "last_tap": ocw_ui::workshop::last_tap().map(|(a, s)| [a.x, a.y, s.x, s.y]),
        "stations": ocw_ui::workshop::room_items().iter().map(|(n, p)| serde_json::json!({
            "name": n,
            "at": [p.x, p.y],
        })).collect::<Vec<_>>(),
        "rider_yaw": v.rider.as_ref().map(|r| r.yaw),
        "eye": [v.eye.x, v.eye.y, v.eye.z],
        "target": [v.target.x, v.target.y, v.target.z],
        // The open page of the panel (4T), and what a press can hit now.
        "page": ocw_ui::workshop::page_json(v),
        "rider": v.rider.as_ref().map(|r| serde_json::json!({
            "jersey": r.look.jersey.to_string(),
            "pattern": r.look.pattern.id(),
            "socks": r.look.design.socks.map(|c| c.to_string()),
            "shorts": r.look.design.shorts.map(|c| c.to_string()),
            "kit": r.kit,
            "gloves": r.look.design.gloves.map(|c| c.to_string()),
        })),
        "status": v.status,
        "hearts": v.hearts,
        "go_ride": v.go_ride,
    })
    .to_string()
}

/// Whether a picture taken now has its light (`window.ocw.pictureLight()`).
static PICTURE_LIGHT_JSON: Mutex<String> = Mutex::new(String::new());

/// The page asked since the last frame that looked.
static PICTURE_LIGHT_ASKED: AtomicBool = AtomicBool::new(false);

pub fn picture_light_json() -> String {
    PICTURE_LIGHT_ASKED.store(true, Ordering::Relaxed);
    PICTURE_LIGHT_JSON.lock().expect("not poisoned").clone()
}

fn publish_picture_light(
    grid: Option<ResMut<ocw_render::light_grid::GridLight>>,
    time: Res<Time<Real>>,
    (mut last, mut waits_s): (Local<Option<(bool, u32)>>, Local<f32>),
) {
    let Some(mut grid) = grid else { return };
    let ready = grid.in_pictures();
    // Who asks waits for a picture, and asks again.
    *waits_s = if PICTURE_LIGHT_ASKED.swap(false, Ordering::Relaxed) {
        1.0
    } else {
        *waits_s - time.delta_secs()
    };
    grid.hurry(*waits_s > 0.0);
    // The line some times a second, the answer at once.
    let n = last.map_or(0, |l| l.1 + 1);
    if last.is_none_or(|l| l.0 != ready) || n >= 20 {
        *last = Some((ready, 0));
        *PICTURE_LIGHT_JSON.lock().expect("not poisoned") =
            serde_json::json!({"ready": ready, "line": grid.status()}).to_string();
    } else {
        *last = Some((ready, n));
    }
}

/// Hide the page's ride tips from the workshop's first frame. Back queues
/// the menu for the next app frame, so wait for that frame before resuming.
/// A browser may draw many frames in between.
#[derive(Default)]
struct WorkshopTips {
    was_open: bool,
    paused: bool,
}

impl WorkshopTips {
    fn update(&mut self, open: bool) -> Option<bool> {
        let paused = open || self.was_open;
        self.was_open = open;
        let changed = paused != self.paused;
        self.paused = paused;
        changed.then_some(paused)
    }
}

fn publish_workshop(
    view: Option<Res<ocw_render::workshop::WorkshopView>>,
    drawn: Option<Res<ocw_render::workshop::WorkshopDrawn>>,
    cover: Option<Res<ocw_ui::start_cover::StartCover>>,
    session: Option<Res<crate::plugin::Session>>,
    mut compiled: Local<u64>,
    mut tips: Local<WorkshopTips>,
) {
    if let Some(c) = &cover {
        // While covered and the first seconds after (the frame trace), with
        // the rider's distance (the test: no metre before the cover goes);
        // later at each pipeline compiled (10G *Pipelines under the cover*).
        let now = ocw_render::switches::compiled_total();
        if c.covered() || c.trace_ms.len() < ocw_ui::start_cover::TRACE_FRAMES || *compiled != now {
            *compiled = now;
            let mut v: serde_json::Value = serde_json::from_str(&c.json()).unwrap_or_default();
            v["distance_m"] =
                serde_json::json!(session.as_ref().map(|s| s.0.client.state().distance));
            *START_COVER_JSON.lock().expect("not poisoned") = v.to_string();
        }
    } else if let Some(s) = &session {
        // No cover (`?cover=0`): the distance alone (the measurement of
        // the start as it was before the cover).
        *START_COVER_JSON.lock().expect("not poisoned") =
            serde_json::json!({"distance_m": s.0.client.state().distance}).to_string();
    }
    // A fresh ride can drop the view altogether.
    if let Some(paused) = tips.update(view.as_ref().is_some_and(|v| v.open)) {
        #[cfg(target_arch = "wasm32")]
        let _ = crate::browser::call_page("ocwScreen", "workshop", &[paused.into()]);
        #[cfg(not(target_arch = "wasm32"))]
        let _ = paused;
    }
    let Some(view) = view else { return };
    let drawn_changed = drawn.as_ref().is_some_and(|d| d.is_changed());
    if view.is_changed() || drawn_changed || WORKSHOP_JSON.lock().expect("not poisoned").is_empty()
    {
        let mut v: serde_json::Value =
            serde_json::from_str(&workshop_view_json(&view)).unwrap_or_default();
        if let Some(d) = &drawn {
            v["targets"] = serde_json::json!(
                d.targets
                    .iter()
                    .map(|(n, r)| serde_json::json!({"name": n, "rect": r}))
                    .collect::<Vec<_>>()
            );
            v["focus"] = serde_json::json!(
                d.focus
                    .as_ref()
                    .map(|(n, p)| serde_json::json!({"name": n, "at": [p.x, p.y]}))
            );
            v["back_shown"] = serde_json::json!(d.targets.iter().any(|(n, _)| n == "back"));
            // The bones of the rider's parts as rendered (the skeleton after
            // the transform propagation): the tests check each part on its
            // bone.
            v["bones"] = serde_json::json!(
                d.bones
                    .iter()
                    .map(|p| p.map(|p| [p.x, p.y]))
                    .collect::<Vec<_>>()
            );
        }
        *WORKSHOP_JSON.lock().expect("not poisoned") = v.to_string();
    }
}

/// The start cover as JSON for the page (`window.ocw.startCover()`).
static START_COVER_JSON: Mutex<String> = Mutex::new(String::new());

pub fn start_cover_json() -> String {
    START_COVER_JSON.lock().expect("not poisoned").clone()
}

/// The HUD's navigation map as JSON for the page (`window.ocw.hudMap()`:
/// the Devices panel steps above it; the browser test checks it).
static MAP_JSON: Mutex<String> = Mutex::new(String::new());

pub fn map_json() -> String {
    MAP_JSON.lock().expect("not poisoned").clone()
}

/// The map's JSON: shown, its box (CSS px: left, top, width, height),
/// the banner, the zoom, day or night, the tiles drawn so far, Unicorn
/// flight (north-up round the unicorn, spec 3.2 Q7) and the point it is
/// centred on; the workout panel's box beside it (CSS px, spec 3.2 Q1;
/// `null` without a workout); the navi's screen (`null` hidden), whether
/// it switched to it by itself, and a field screen's text (3.2 H2); the row
/// over it (title, clock, lights of the gradient lit; 3.2 *One device*); the
/// slim bar's box in the navi's place and its values (an upright phone at
/// a junction).
pub fn map_view_json(
    info: &ocw_render::navi_map::NaviMapInfo,
    navi: Option<&ocw_render::navi_screens::NaviShown>,
    workout: Option<&ocw_render::workout::WorkoutPanelInfo>,
) -> String {
    serde_json::json!({
        "shown": info.rect.is_some(),
        "rect": info.rect,
        // The race panel can replace the map on a phone. The renderer
        // keeps the last banner until the map returns. It may still name
        // a course that the rider has since left in Wild mode.
        "banner": if info.rect.is_some() { info.banner.as_str() } else { "" },
        "level": info.level,
        "auto": info.auto,
        "night": info.shade == ocw_render::navi_map::Shade::Night,
        "tiles": info.tiles_drawn,
        "flight": info.flight,
        "centre": info.centre,
        "workout": workout.and_then(|w| w.screen),
        "workout_compact": workout.is_some_and(|w| w.compact),
        "screen": navi.and_then(|n| n.screen).map(|s| s.word()),
        "screen_auto": navi.is_some_and(|n| n.automatic),
        "screen_text": navi.map_or("", |n| n.text.as_str()),
        "title": navi.map_or("", |n| n.top.title.as_str()),
        "clock": navi.map_or("", |n| n.top.clock.as_str()),
        "lights": navi.map_or(0, |n| n.top.lights.lit),
        "bar": info.bar.map(|b| b.screen),
        "bar_text": navi.map_or_else(String::new, |n| {
            let fields: Vec<String> = n.bar.iter().map(|f| f.text()).collect();
            fields.join(" | ")
        }),
    })
    .to_string()
}

fn publish_map(
    info: Option<Res<ocw_render::navi_map::NaviMapInfo>>,
    navi: Option<Res<ocw_render::navi_screens::NaviShown>>,
    workout: Option<Res<ocw_render::workout::WorkoutPanelInfo>>,
) {
    let Some(info) = info else { return };
    let changed = info.is_changed()
        || navi.as_ref().is_some_and(|n| n.is_changed())
        || workout.as_ref().is_some_and(|w| w.is_changed());
    if changed || MAP_JSON.lock().expect("not poisoned").is_empty() {
        *MAP_JSON.lock().expect("not poisoned") =
            map_view_json(&info, navi.as_deref(), workout.as_deref());
    }
}

/// The HUD's layout as JSON for the page (`window.ocw.hudLayout()`, spec
/// 3.2 *Phone layout*: the WebKit iPhone checks).
static HUD_LAYOUT_JSON: Mutex<String> = Mutex::new(String::new());

pub fn hud_layout_json() -> String {
    HUD_LAYOUT_JSON.lock().expect("not poisoned").clone()
}

/// The layout's JSON: compact / narrow, the screen's fit and the applied
/// HUD scale, the boxes (CSS px: left, top, width, height) of the top
/// panel, the top-right column and the profile, the top panel's lines.
pub fn hud_layout_view_json(
    layout: &ocw_render::hud_fit::HudLayout,
    ui_scale: f32,
    boxes: &ocw_render::hud::HudBoxes,
    touch: &ocw_render::touch_hud::TouchLayout,
    voice: &ocw_render::voice_panel::VoicePanelInfo,
    junction: Option<(&ocw_render::JunctionView, bevy::math::Rect)>,
) -> String {
    // Where a finger meets each arrow, and the choice (the page tests).
    let taps = junction.map(|(j, fan)| {
        let angles: Vec<f64> = j.exits.iter().map(|e| e.angle_deg).collect();
        let g = ocw_render::junction::FanGeometry::of_box(fan);
        ocw_render::junction::fan_slots(&angles)
            .into_iter()
            .map(|a| g.on_arm(a).to_array())
            .collect::<Vec<_>>()
    });
    serde_json::json!({
        "compact": layout.compact,
        "narrow": layout.narrow,
        "fit": layout.fit,
        "ui_scale": ui_scale,
        "top_panel": boxes.top_panel,
        "top_right": boxes.top_right,
        // The column's printed lines and the voice status panel under
        // them (spec 7.1.13); `voice_clear`: null, or what overlaps.
        "top_right_lines": boxes.top_right_lines,
        "voice_panel": boxes.voice_panel,
        "voice_clear": boxes.voice_clear().err(),
        "voice_shape": format!("{:?}", voice.shape).to_lowercase(),
        "voice_rows": voice.rows,
        "profile": boxes.profile,
        "gps": boxes.gps,
        // The small lines in the top panel (the credits) and the lower
        // left box (the echo test, the voice notices).
        "credit": boxes.credit,
        "voice_box": boxes.voice_box,
        "junction_fan": boxes.junction_fan,
        "junction_taps": taps,
        "junction_selected": junction.map(|(j, _)| j.selected),
        // The touch steering's first-ride tip, the slot of the page's
        // screen tip (portrait) and the chevrons (spec 3.2.3).
        "touch_tip": boxes.touch_tip,
        "banner_slot": touch.banner,
        "chevrons": touch.chevrons,
        // The menu button and the hide button (☰, the eye).
        "buttons": touch.buttons,
        // The console button beside them.
        "console_button": touch.console,
        // The slot of the page's Devices button after it.
        "devices_slot": touch.devices,
        // The slot of the page's Where I am button, the last.
        "here_slot": touch.here,
        // The bands of the faster / slower marks and feedback.
        "zone_bands": touch.zone_bands,
        "big_lines": boxes.big_lines,
        "small_lines": boxes.small_lines,
        "text": boxes.text,
    })
    .to_string()
}

#[allow(clippy::too_many_arguments)] // a Bevy system
fn publish_hud_layout(
    layout: Option<Res<ocw_render::hud_fit::HudLayout>>,
    scale: Option<Res<UiScale>>,
    boxes: Option<Res<ocw_render::hud::HudBoxes>>,
    touch: Option<Res<ocw_render::touch_hud::TouchLayout>>,
    voice: Option<Res<ocw_render::voice_panel::VoicePanelInfo>>,
    choice: Option<Res<ocw_render::junction_clear::JunctionBox>>,
    view: Option<Res<ocw_render::RideView>>,
    mut told: Local<Option<(usize, usize, bevy::math::Rect)>>,
) {
    let (Some(layout), Some(boxes)) = (layout, boxes) else {
        return;
    };
    let changed = layout.is_changed()
        || boxes.is_changed()
        || touch.as_ref().is_some_and(|t| t.is_changed())
        || voice.as_ref().is_some_and(|v| v.is_changed());
    let junction = view
        .as_ref()
        .and_then(|v| v.junction.as_ref())
        .zip(choice.and_then(|c| c.fan));
    let now = junction.map(|(j, r)| (j.exits.len(), j.selected, r));
    let changed = changed || now != *told;
    *told = now;
    if changed || HUD_LAYOUT_JSON.lock().expect("not poisoned").is_empty() {
        let none = ocw_render::touch_hud::TouchLayout::default();
        *HUD_LAYOUT_JSON.lock().expect("not poisoned") = hud_layout_view_json(
            &layout,
            scale.map_or(1.0, |s| s.0),
            &boxes,
            touch.as_deref().unwrap_or(&none),
            voice.as_deref().unwrap_or(&Default::default()),
            junction,
        );
    }
}

/// [`view_json`] with the tap targets' boxes (CSS px: `rows` – each
/// item's `[left, top, width, height]` or null –, `arrows` – `[item, −1 |
/// +1, left, top, width, height]` of the value rows' ‹ ›): the touch
/// tests tap them.
pub fn view_json_with_boxes(
    v: &ocw_render::menu::MenuView,
    boxes: &ocw_render::menu::MenuBoxes,
) -> String {
    let mut j: serde_json::Value = serde_json::from_str(&view_json(v)).unwrap_or_default();
    j["rows"] = serde_json::json!(boxes.rows);
    // The echo test page's meters (spec 7.1.14).
    j["scope"] = serde_json::json!(boxes.scope);
    j["arrows"] = serde_json::json!(
        boxes
            .arrows
            .iter()
            .map(|(i, d, r)| serde_json::json!([i, d, r[0], r[1], r[2], r[3]]))
            .collect::<Vec<_>>()
    );
    j.to_string()
}

/// The menu's JSON with `text_rows`: the items that are text fields.
pub fn with_text_rows(json: &str, rows: &[usize]) -> String {
    let mut j: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    j["text_rows"] = serde_json::json!(rows);
    j.to_string()
}

/// `boxes` × `s` (logical px → CSS px).
pub fn scaled_boxes(boxes: &ocw_render::menu::MenuBoxes, s: f32) -> ocw_render::menu::MenuBoxes {
    let r = |b: [f32; 4]| b.map(|v| v * s);
    ocw_render::menu::MenuBoxes {
        rows: boxes.rows.iter().map(|b| b.map(r)).collect(),
        arrows: boxes.arrows.iter().map(|&(i, d, b)| (i, d, r(b))).collect(),
        scope: boxes.scope.map(r),
        beside: boxes.beside.iter().map(|&(e, b)| (e, r(b))).collect(),
        panels: boxes.panels.iter().map(|&b| r(b)).collect(),
    }
}

/// Publishes the menu and the settings for the page when they change.
fn publish(
    view: Res<ocw_render::menu::MenuView>,
    boxes: Option<Res<ocw_render::menu::MenuBoxes>>,
    settings: Option<Res<crate::settings::WebSettings>>,
    css: Option<Res<crate::pointer_scale::CanvasCss>>,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    text_rows: Option<Res<ocw_ui::text_entry::TextRows>>,
) {
    let boxes_changed = boxes.as_ref().is_some_and(|b| b.is_changed())
        || css.as_ref().is_some_and(|c| c.is_changed())
        || text_rows.as_ref().is_some_and(|t| t.is_changed());
    if view.is_changed() || boxes_changed || MENU_JSON.lock().expect("not poisoned").is_empty() {
        let none = ocw_render::menu::MenuBoxes::default();
        let boxes = boxes.as_deref().unwrap_or(&none);
        // The boxes are the window's logical px; the page's CSS px differ
        // where a capped canvas kept the device's pixels (Firefox).
        let s = crate::pointer_scale::css_per_logical(
            windows.single().ok(),
            css.as_deref().and_then(|c| c.0),
        );
        let json = if s == 1.0 {
            view_json_with_boxes(&view, boxes)
        } else {
            view_json_with_boxes(&view, &scaled_boxes(boxes, s))
        };
        // The text fields' items: a touch there focuses the page's text
        // input in the touch's own handler, so the phone raises its
        // keyboard (spec 3.2.1 *Text fields*).
        *MENU_JSON.lock().expect("not poisoned") =
            with_text_rows(&json, text_rows.as_deref().map_or(&[], |t| &t.0));
    }
    if let Some(s) = settings
        && s.is_changed()
    {
        *SETTINGS_TEXT.lock().expect("not poisoned") = ocw_client::settings::SETTINGS
            .iter()
            .map(|d| (d.key.to_string(), s.value(d.key).to_string()))
            .collect();
    }
}

/// The outputs for Settings → Audio (the page's `setSinkId` list), once
/// a second.
fn audio_devices(
    time: Res<Time>,
    audio: Option<ResMut<crate::audio::WebAudio>>,
    settings: Option<Res<crate::settings::WebSettings>>,
    mut menu: ResMut<ocw_ui::menu::AudioDeviceMenu>,
    mut next: Local<f64>,
) {
    let now = time.elapsed_secs_f64();
    let Some(mut audio) = audio else { return };
    if now < *next {
        return;
    }
    *next = now + 1.0;
    let names = audio.devices();
    let saved = settings
        .map(|s| s.value("audio.output").to_string())
        .filter(|s| s != "default");
    let new = ocw_client::menu::pages::AudioDevices {
        fell_back: saved.as_ref().is_some_and(|s| !names.contains(s)),
        current: saved,
        names,
    };
    if menu.0 != new {
        menu.0 = new;
    }
}

/// The browser's own pages: the World page of the page's world (no
/// switching in the ride: another world is another page), the bundled
/// workouts.
fn web_rows(world: &World, page: sub::Page) -> Option<Vec<Row>> {
    match page {
        sub::Page::WorldHome => {
            let name = world
                .get_resource::<crate::world::WorldStream>()
                .and_then(|s| s.identity.clone())
                .or_else(|| {
                    world
                        .get_resource::<RideView>()
                        .map(|v| v.course_name().to_owned())
                })
                .unwrap_or_default();
            let tm = world
                .get_resource::<ocw_ui::timemachine::TimeMachine>()
                .map(|t| t.0.clone())
                .unwrap_or_default();
            let weather = world
                .get_resource::<ocw_ui::weather::WeatherMenu>()
                .map(|w| w.0.clone())
                .unwrap_or_default();
            let home = WorldHome {
                name,
                // Change world (spec 3.2.1): the server's streamed worlds,
                // as on the desktop.
                switch: true,
                routes: route_rows(world)
                    .iter()
                    .filter(|r| r.confirm.is_some())
                    .count(),
                // Unicorn mode (spec §14 Phase 13 G5): as on the desktop.
                god: Some(ocw_ui::god::MENU_NAME),
                ..WorldHome::default()
            };
            Some(sub::world_home_rows(&home, &tm, &weather))
        }
        // World → Where to ride (spec 4.7.5 E6): the places and Download
        // for offline, the same rows as on the desktop; no worlds (one
        // world, E6 part 2).
        sub::Page::Worlds => Some(ocw_ui::places::where_rows(world)),
        sub::Page::Workouts => {
            let now = world
                .get_resource::<Session>()
                .and_then(|s| s.0.devices.workout.now());
            Some(sub::workout_rows(now.as_ref(), &sub::example_workouts()))
        }
        // Navi → Routes (spec 2.7 Q1 (a)): the page's world package's
        // routes and the route library's of that world, the shared list.
        sub::Page::Routes => Some(route_rows(world)),
        // The desktop's files, switches and profiles are not in the
        // browser's menu (`ocw_client::menu::model::Platform`).
        p if p.is_ride_page() => Some(Vec::new()),
        _ => None,
    }
}

/// The pages `world.open` opened (natively: the tests read them).
#[derive(Resource, Default, Debug)]
pub struct OpenedPages(pub Vec<String>);

/// `world.open SPEC [--start X,Z | --at LAT,LON]` in the browser: the page
/// of that world (another world is another page; a free ride, the page's
/// other options kept), starting on the road nearest the start when given
/// (`near=` / `at=`, a start point picked on the globe, spec 3.2.1 *Start
/// point on the globe*).
pub fn open_world(
    world: &mut World,
    spec: &str,
    start: Option<ocw_worldstore::world_list::StartAt>,
) -> Result<String, String> {
    if spec.is_empty() {
        return Err("world.open needs a world URL".into());
    }
    let q = ocw_client::menu::streamed::page_query_at(&page_query(), spec, start);
    world
        .get_resource_or_insert_with(OpenedPages::default)
        .0
        .push(q.clone());
    open_page(&q)?;
    Ok(format!("opening {spec}"))
}

/// `room.join` in the browser (spec 3.2.1 *Riding with others at a
/// place*): the page of the room from the picked place.
fn open_room(world: &mut World, j: &ocw_ui::rooms::RoomJoin) -> Result<String, String> {
    if j.info.webtransport.is_none() || j.info.cert_hashes.is_empty() {
        return Err("this ride takes no browsers".into());
    }
    let at =
        j.at.or_else(|| j.info.start.as_ref().map(|s| (s.lat, s.lon)))
            .ok_or("the server does not say where this ride starts")?;
    let q = ocw_client::menu::streamed::room_query(
        &page_query(),
        &j.room,
        at,
        j.alone
            .as_ref()
            .map(|(spec, start)| (spec.as_str(), *start)),
    );
    world
        .get_resource_or_insert_with(OpenedPages::default)
        .0
        .push(q.clone());
    open_page(&q)?;
    Ok(format!(
        "joining the room {}: the page starts again",
        j.room
    ))
}

/// The room of the page's shared ride, when it is one of the server with
/// the join info `url`.
fn riding_room(world: &World, url: &str) -> Option<String> {
    let s = &world.get_resource::<crate::plugin::Session>()?.0;
    let of = s.rejoin.info.as_ref().is_some_and(|(u, _)| u == url);
    (s.is_remote() && of).then(|| {
        s.client
            .room()
            .unwrap_or(ocw_client::public::MAIN_ROOM)
            .to_owned()
    })
}

/// The ride's roads round a place ([`crate::world::WorldStream`]).
fn roads_ready(world: &mut World, lat: f64, lon: f64) -> bool {
    let Some(p) = ocw_ui::client(world)
        .and_then(|c| c.geo_projection())
        .map(|g| g.project(lat, lon))
    else {
        return true;
    };
    world
        .get_resource_mut::<crate::world::WorldStream>()
        .is_none_or(|mut s| s.roads_ready(p))
}

/// *Ride here alone* on the page of a room that refused the rider (full,
/// closed on the way): the ride alone at the picked place, as HTML.
pub fn alone_link(query: &str) -> String {
    ocw_client::menu::streamed::alone_query(query)
        .map(|q| {
            let q = q
                .replace('&', "&amp;")
                .replace('"', "&quot;")
                .replace('<', "&lt;");
            format!(
                "<div class=\"ocw-wait-links\"><a href=\"{q}\">{}</a></div>",
                ocw_client::menu::rooms::ALONE
            )
        })
        .unwrap_or_default()
}

/// Asks the page's server (natively – tests – nobody answers).
fn fetch_text(url: String, inbox: ocw_ui::rooms::TextInbox) {
    #[cfg(target_arch = "wasm32")]
    crate::browser::fetch_room_text(url, inbox);
    #[cfg(not(target_arch = "wasm32"))]
    {
        *inbox.lock().expect("not poisoned") = Some(Err(format!("{url}: connection refused")));
    }
}

/// The planned rides of the page's server (spec 3.2.8 stage 7): a calendar
/// file is a download.
pub fn planned_source() -> ocw_ui::planned::PlannedSource {
    ocw_ui::planned::PlannedSource {
        fetch: std::sync::Arc::new(fetch_text),
        save: Some(|_, name, text| {
            #[cfg(target_arch = "wasm32")]
            crate::browser::download(name, "text/calendar", text.as_bytes());
            #[cfg(not(target_arch = "wasm32"))]
            let _ = text;
            Ok(format!("{name} (downloaded)"))
        }),
        kept: |_| None,
        keep: |_, _| (),
        // (The page says itself when a ride's room opens: `room_wait`.)
        subscribed: None,
        now: None,
        zone: None,
    }
}

/// The rooms of the page's server for Where to ride (natively – tests –
/// a server that does not answer).
pub fn rooms_source(join_info: Option<String>) -> ocw_ui::rooms::RoomsSource {
    ocw_ui::rooms::RoomsSource {
        url: std::sync::Arc::new(move |_| join_info.clone()),
        fetch: std::sync::Arc::new(fetch_text),
        join: open_room,
        // The page goes; it tells how it went itself (index.html).
        joined: |_| None,
        riding: riding_room,
        roads_ready,
    }
}

/// The browser's world list (spec 3.2.1): the catalogue of the page's
/// server (`config.json`'s join info, else the public server's files
/// site) fetched with `fetch()`; natively (tests) a site that does not
/// answer – no test touches the network.
pub fn world_list_source(
    join_info: Option<&str>,
    trust: ocw_worldstore::world_list::ListTrust,
) -> ocw_ui::world_list::WorldListSource {
    let url = ocw_worldstore::world_list::list_url_for(
        join_info,
        ocw_client::public::PUBLIC_JOIN_INFO,
        ocw_client::public::PUBLIC_WORLD_LIST,
    );
    #[cfg(target_arch = "wasm32")]
    {
        ocw_ui::world_list::WorldListSource {
            kept: crate::browser::kept_world_list(&url, &trust),
            url,
            fetch: std::sync::Arc::new(move |url, inbox| {
                crate::browser::fetch_world_list(url, inbox, trust.clone());
            }),
            open: open_world,
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = trust;
        ocw_ui::world_list::offline_source(&url, open_world)
    }
}

/// Navi → Routes in the browser (spec 2.7 Q1 (a)): the package's routes
/// (`ride.route NAME`), the library's (`ride.library-route ID`: fetched,
/// checked and kept on choice), the last download's error.
pub(crate) fn route_rows(world: &World) -> Vec<Row> {
    use ocw_client::menu::routes;
    let Some(stream) = world.get_resource::<crate::world::WorldStream>() else {
        return vec![ocw_client::menu::pages::info_row(
            "No world on this page",
            Some("?world=ID".into()),
        )];
    };
    let list = stream.route_list();
    let names: Vec<&str> = list.iter().map(|r| r.name.as_str()).collect();
    let lib = world.get_resource::<crate::routes::WebRouteLibrary>();
    let library = match (lib, &stream.world_id) {
        (Some(l), Some(id)) => l.entries(id, &names),
        _ => Vec::new(),
    };
    let error = lib.and_then(crate::routes::WebRouteLibrary::error);
    // The GPX routes imported in this browser, and *Import GPX …* on a
    // grid world (spec 2.7 stage 3).
    let gpx = world.get_resource::<crate::gpx::WebGpx>();
    let imported = match (gpx, &stream.world_id) {
        (Some(g), Some(id)) => g.entries(id),
        _ => Vec::new(),
    };
    routes::route_rows(
        &list,
        |n| format!("{} \"{n}\"", crate::routes::ROUTE_COMMAND),
        &library,
        &imported,
        error.as_deref(),
        gpx.is_some_and(|g| g.spec.is_some()),
        ocw_ui::settings::units(world),
    )
}

fn unix_now() -> i64 {
    web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Records the ride once a second; FIT laps at workout steps and event
/// parts (as on the desktop).
fn record(
    time: Res<Time>,
    session: Option<Res<Session>>,
    mut rec: ResMut<WebRecording>,
    mut marks_seen: Local<usize>,
) {
    let Some(session) = session else { return };
    if !rec.enabled {
        return;
    }
    let s = &session.0;
    let now = time.elapsed_secs_f64();
    observe_client(&mut rec.recorder, &s.client, now, unix_now());
    // The connection's gaps (spec 6.2 *Rejoin*): FIT markers, one file.
    let marks = &s.rejoin.marks;
    if *marks_seen > marks.len() {
        *marks_seen = 0;
    }
    for &(lost, at) in &marks[*marks_seen..] {
        rec.recorder.mark_connection(lost, at);
    }
    *marks_seen = marks.len();
    let n = rec.recorder.records().len();
    let v = s.client.virtual_power();
    rec.virtual_s.truncate(n);
    while rec.virtual_s.len() < n {
        rec.virtual_s.push(v);
    }
    let key = (s.devices.workout.lap_count(), s.client.event_lap_segment());
    if starts_lap(rec.last_lap, key) {
        rec.recorder.mark_lap(now);
    }
    rec.last_lap = key;
}

/// REC in the HUD while a video is recorded (as on the desktop).
fn show_video(time: Res<Time>, video: Res<Video>, mut view: ResMut<RideView>) {
    let rec = video.0.as_ref().map(|(_, t0)| time.elapsed_secs_f64() - t0);
    if view.recording_s != rec {
        view.recording_s = rec;
    }
}

/// Whether rides also download a GPX file (setting `recording.gpx`, on).
pub fn gpx_on(world: &World) -> bool {
    world
        .get_resource::<crate::settings::WebSettings>()
        .is_none_or(|s| ocw_client::ride_gpx::enabled(&s.settings))
}

/// `ride.save`: the ride so far as a FIT download (and a GPX file beside
/// it, spec 3.2.4a); a new recording starts.
pub(crate) fn save_ride(world: &mut World) -> Result<String, String> {
    // The ride ends: a Strava recording in it is written too.
    crate::strava::stop(world);
    let (ride, virtual_s) = {
        let mut rec = world.resource_mut::<WebRecording>();
        let ride = rec
            .recorder
            .finish()
            .ok_or("nothing to save yet (a ride needs two records, one a second)")?;
        (ride, std::mem::take(&mut rec.virtual_s))
    };
    // Signed in: the ride's summary for the account (Q19 / Q20).
    let credited = world
        .get_resource::<crate::plugin::Session>()
        .is_some_and(|s| s.0.client.hearts_credited());
    match crate::workshop::queue_ride(world, &ride.activity, &virtual_s, credited) {
        Ok(id) => info!(ride = %id, "ride summary queued for the account"),
        Err(why) => info!("no ride summary for the account: {why}"),
    }
    let name = download_name(ride.activity.start_unix_s);
    let bytes = ocw_fit::encode(&ride.activity);
    let (n, km) = (
        ride.activity.records.len(),
        ride.activity.records.last().map_or(0.0, |r| r.distance_m) / 1000.0,
    );
    let downloads = world.resource::<Downloads>().clone();
    (downloads.0)(&name, "application/vnd.ant.fit", bytes.clone());
    if gpx_on(world)
        && let Some(gpx) = ocw_client::ride_gpx::gpx_text(&ride.meta.name, &ride.activity)
    {
        (downloads.0)(
            &ocw_client::ride_gpx::gpx_name(&name),
            "application/gpx+xml",
            gpx.into_bytes(),
        );
    }
    // The training history (spec §14 Phase 7), with the world of the page.
    let world_name = world
        .get_resource::<crate::world::WorldStream>()
        .and_then(|s| s.identity.clone())
        .unwrap_or_default();
    let route = world
        .get_resource::<RideView>()
        .map(|v| v.course_name().to_owned())
        .unwrap_or_default();
    let entry = ocw_client::history::RideEntry::from_activity(
        &ride.activity,
        ocw_client::history::RideContext {
            id: ocw_client::recording::file_stem(ride.activity.start_unix_s),
            world: world_name,
            route,
            ..Default::default()
        },
    );
    let id = entry.id.clone();
    let kept = match ocw_ui::history::add_ride(world, entry, Some(bytes.clone())) {
        Ok(()) => "",
        Err(_) => " (the training history is not saved on this page)",
    };
    // Its FIT file in OPFS: the export works after a reload (7A).
    if let Some(k) = world.get_resource::<crate::fitstore::FitKeeper>() {
        k.keep(&id, bytes);
    }
    Ok(format!(
        "ride saved: {name} ({n} records, {km:.2} km); a new recording starts{kept}"
    ))
}

/// `video …`: the page's recorder on the canvas.
fn video(world: &mut World, action: &str) -> Result<String, String> {
    let recording = world.resource::<Video>().0.clone();
    let start = match action {
        "start" => true,
        "stop" => false,
        "status" => {
            return Ok(match &recording {
                Some((name, _)) => format!("recording {name}"),
                None => "no video is being recorded".into(),
            });
        }
        _ => recording.is_none(),
    };
    match (start, recording) {
        (true, Some((name, _))) => Ok(format!("already recording {name}")),
        (false, None) => Err("no video is being recorded".into()),
        (true, None) => {
            let t = world
                .get_resource::<MediaNow>()
                .copied()
                .unwrap_or_default();
            let name = capture_name(&t.0, "webm");
            start_video(&name)?;
            let now = world.resource::<Time>().elapsed_secs_f64();
            world.resource_mut::<Video>().0 = Some((name.clone(), now));
            Ok(format!("recording video {name}"))
        }
        (false, Some((name, _))) => {
            stop_video()?;
            world.resource_mut::<Video>().0 = None;
            Ok(format!("video {name}: downloading"))
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn start_video(name: &str) -> Result<(), String> {
    crate::browser::video_start(name)
}

#[cfg(target_arch = "wasm32")]
fn stop_video() -> Result<(), String> {
    crate::browser::video_stop()
}

#[cfg(not(target_arch = "wasm32"))]
fn start_video(_name: &str) -> Result<(), String> {
    Err("no video recorder outside the browser".into())
}

#[cfg(not(target_arch = "wasm32"))]
fn stop_video() -> Result<(), String> {
    Err("no video recorder outside the browser".into())
}

fn register_commands(app: &mut App) {
    // `world trust …` (spec §4.7 *User keys*) and the trust dialog's lines
    // for the streamed world.
    app.console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("world")
            .about("The world keys you trust (the page's world: World -> About)")
            .subcommand_required(true)
            .subcommand(ocw_ui::trust::command())
            .subcommand(
                Command::new("continue")
                    .hide(true)
                    .about("Go on streaming the world (its key is trusted now)"),
            )
            .subcommand(
                Command::new("stop")
                    .hide(true)
                    .about("Do not load the world (its key was not trusted)"),
            ),
        |world, m| match m.subcommand() {
            Some(("trust", t)) => ocw_ui::trust::run(world, t),
            Some(("continue", _)) => crate::world::answer_trust(world, true),
            Some(("stop", _)) => crate::world::answer_trust(world, false),
            _ => Err("world trust list | add KEY | remove FINGERPRINT".into()),
        },
    ));
    // The bike computer in VR (the settings `vr.computer_size` / `tilt`):
    // the desktop's `vr computer …`, shared (`ocw_render::vr::computer::
    // command`); the browser's headset is WebXR (Enter VR on the page).
    app.console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("vr")
            .about("VR in the browser (WebXR: Enter VR on the page): computer size PERCENT | tilt DEG (the bike computer on the bar)")
            .arg(Arg::new("action").value_parser(["computer"]).required(true))
            .arg(Arg::new("value"))
            .arg(Arg::new("amount").allow_hyphen_values(true)),
        |world, m| {
            let value = m.get_one::<String>("value").map(String::as_str);
            let amount = m.get_one::<String>("amount").map(String::as_str);
            ocw_render::vr::computer::command(world, value, amount)
        },
    ));
    app.console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("ride.save").about(
            "Download the ride so far as a FIT file (named with its start); a new recording starts",
        ),
        |world, _| save_ride(world),
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("video")
            .about(
                "Record a video of the ride (WebM, with the game sound), downloaded when it stops",
            )
            .arg(
                Arg::new("action")
                    .value_parser(["start", "stop", "toggle", "status"])
                    .default_value("toggle"),
            ),
        |world, m| {
            let a = m.get_one::<String>("action").expect("has default").clone();
            video(world, &a)
        },
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::SessionConfig;
    use ocw_render::console::{ConsoleCorePlugin, ConsoleState};
    use ocw_render::menu::MenuView;
    use ocw_worldstore::made_up_site::{Region, Site};

    #[test]
    fn screen_tips_wait_for_the_queued_menu_and_stay_hidden_on_reentry() {
        let mut tips = WorkshopTips::default();
        assert_eq!(tips.update(false), None);
        assert_eq!(tips.update(true), Some(true));
        assert_eq!(tips.update(true), None);
        assert_eq!(tips.update(false), None);
        assert_eq!(tips.update(true), None);
        assert_eq!(tips.update(false), None);
        assert_eq!(tips.update(false), Some(false));
        assert_eq!(tips.update(false), None);
    }

    /// The user's Firefox of 2026-12-16 (devicePixelRatio 1.25, Low; menu
    /// rows that did not light up under the mouse or could not be reached,
    /// a camera that did not turn): the browser's glue with the pointer fix
    /// at 1.25 – uncapped, capped at 1× with the canvas kept at the
    /// device's pixels (Firefox) and capped with the canvas shrunk to 1×
    /// (Chromium) – and the mouse as winit gives it while the canvas lacks
    /// the keyboard focus: the cursor's moves (`CursorMoved`, the window's
    /// cursor, device px) but no `MouseMotion`. The frame's readers see the
    /// pointer where the UI draws that place of the page (logical px: the
    /// CSS place × the logical width over the CSS width), a row the pointer
    /// moves onto takes the focus, a left-button drag turns the chase
    /// camera, the wheel zooms it, and the window's cursor is winit's at
    /// every frame's end (no "could not set cursor position").
    #[test]
    fn the_mouse_at_1_25_hovers_the_menu_and_turns_the_camera_without_focus() {
        use bevy::input::mouse::{
            AccumulatedMouseMotion, AccumulatedMouseScroll, MouseScrollUnit, MouseWheel,
        };
        use bevy::math::DVec2;
        use bevy::window::{CursorMoved, PrimaryWindow, WindowEvent};
        use ocw_render::camera::CameraOrbit;
        use ocw_render::menu::{MenuPointer, MenuPointerEvent};

        #[derive(Resource, Default)]
        struct Seen(Vec<(Option<Vec2>, Vec<Vec2>)>);
        fn read(
            w: Query<&Window, With<PrimaryWindow>>,
            mut moved: MessageReader<CursorMoved>,
            mut seen: ResMut<Seen>,
        ) {
            let at = w.single().ok().and_then(Window::cursor_position);
            seen.0
                .push((at, moved.read().map(|c| c.position).collect()));
        }

        // The page's canvas: 2007 × 1118 CSS px at devicePixelRatio 1.25.
        let css = Vec2::new(2007.0, 1118.0);
        for (case, physical, cap) in [
            ("uncapped", UVec2::new(2509, 1398), None),
            (
                "Low, the canvas at the device's px",
                UVec2::new(2509, 1398),
                Some(1.0),
            ),
            (
                "Low, the canvas shrunk to 1×",
                UVec2::new(2007, 1118),
                Some(1.0),
            ),
        ] {
            let mut app = app(DownloadLog::default());
            app.init_resource::<ButtonInput<MouseButton>>()
                .init_resource::<AccumulatedMouseMotion>()
                .init_resource::<AccumulatedMouseScroll>()
                .init_resource::<Seen>()
                .add_message::<bevy::input::mouse::MouseMotion>()
                .add_message::<MouseWheel>()
                .add_message::<CursorMoved>()
                .add_message::<WindowEvent>()
                .add_message::<bevy::input::touch::TouchInput>()
                .add_systems(
                    PreUpdate,
                    (
                        bevy::input::mouse::accumulate_mouse_motion_system,
                        bevy::input::mouse::accumulate_mouse_scroll_system,
                    )
                        .in_set(bevy::input::InputSystems),
                )
                .add_systems(Update, read)
                .add_plugins((
                    crate::pointer_scale::PointerScalePlugin,
                    ocw_render::camera::CameraPlugin,
                ))
                .insert_resource(crate::pointer_scale::CanvasCss(Some(css)));
            let mut window = Window::default();
            window
                .resolution
                .set_physical_resolution(physical.x, physical.y);
            window.resolution.set_scale_factor(1.25);
            window.resolution.set_scale_factor_override(cap);
            let win = app.world_mut().spawn((window, PrimaryWindow)).id();
            // The app's first frame, which spawns the camera, is over.
            app.world_mut()
                .spawn((Transform::default(), ocw_render::camera::FollowCamera));
            let logical_per_css = app.world().get::<Window>(win).unwrap().width() / css.x;
            run_for(&mut app, 600);
            console(&mut app, "set controls.camera_return stay");
            console(&mut app, "camera.orbit 0 22 7");
            // One frame of winit's events for a move of the pointer to
            // `at` (CSS px) – no MouseMotion: the canvas has no focus.
            let mut last = DVec2::new(1000.0, 600.0) * 1.25;
            let mut step = |app: &mut App, at: Vec2, wheel: f32| {
                let raw = at.as_dvec2() * 1.25;
                let sf = f64::from(cap.unwrap_or(1.25));
                // bevy_winit's delta needs the window's last position,
                // which it has only inside the physical size.
                let inside = |p: DVec2| p.x < f64::from(physical.x) && p.y < f64::from(physical.y);
                let e = CursorMoved {
                    window: win,
                    position: (raw / sf).as_vec2(),
                    delta: inside(last).then(|| ((raw - last) / sf).as_vec2()),
                };
                last = raw;
                app.world_mut()
                    .get_mut::<Window>(win)
                    .unwrap()
                    .set_physical_cursor_position(Some(raw));
                app.world_mut().write_message(e.clone());
                app.world_mut().write_message(WindowEvent::CursorMoved(e));
                if wheel != 0.0 {
                    app.world_mut().write_message(MouseWheel {
                        unit: MouseScrollUnit::Line,
                        x: 0.0,
                        y: wheel,
                        window: win,
                        phase: bevy::input::touch::TouchPhase::Moved,
                    });
                }
                app.world_mut().resource_mut::<Seen>().0.clear();
                app.update();
                // The readers: the pointer where the UI draws `at`.
                let want = at * logical_per_css;
                let seen = &app.world().resource::<Seen>().0;
                let (cursor, moves) = seen.last().expect("a frame");
                assert!(
                    cursor.is_some_and(|c| c.distance(want) < 0.5),
                    "{case}: the window's cursor {cursor:?}, the UI's place {want}"
                );
                assert!(
                    moves.len() == 1 && moves[0].distance(want) < 0.5,
                    "{case}: CursorMoved {moves:?}, the UI's place {want}"
                );
                // bevy_winit's copy of the window is winit's position: it
                // never asks the browser to move the cursor.
                // (winit's position past a canvas shrunk below the device's
                // pixels: the window reports none, as bevy_winit's copy.)
                let w = app.world().get::<Window>(win).unwrap();
                let inside =
                    raw.x < f64::from(w.physical_width()) && raw.y < f64::from(w.physical_height());
                assert_eq!(
                    w.physical_cursor_position(),
                    inside.then_some(raw.as_vec2()),
                    "{case}: the window keeps winit's cursor"
                );
            };
            // The bottom right corner of the page is reachable too.
            step(&mut app, Vec2::new(2000.0, 1110.0), 0.0);
            // The menu: the row under the moving pointer takes the focus
            // (bevy_picking's PointerOver → MenuPointer::Hover, written in
            // the frame of the move).
            console(&mut app, "menu open");
            assert!(view(&app).open);
            for (i, y) in [(3usize, 500.0), (5, 650.0), (1, 350.0)] {
                app.world_mut()
                    .resource_mut::<MenuPointer>()
                    .0
                    .push(MenuPointerEvent::Hover(i));
                step(&mut app, Vec2::new(1000.0, y), 0.0);
                app.update();
                assert_eq!(
                    view(&app).focused,
                    i,
                    "{case}: row {i} takes the focus under the mouse"
                );
            }
            console(&mut app, "menu close");
            assert!(!view(&app).open);
            // The camera: a drag to the right turns it.
            let yaw0 = app.world().resource::<CameraOrbit>().yaw;
            app.world_mut()
                .resource_mut::<ButtonInput<MouseButton>>()
                .press(MouseButton::Left);
            for k in 1..=20 {
                step(&mut app, Vec2::new(1000.0 + 12.0 * k as f32, 600.0), 0.0);
            }
            app.world_mut()
                .resource_mut::<ButtonInput<MouseButton>>()
                .release(MouseButton::Left);
            let yaw1 = app.world().resource::<CameraOrbit>().yaw;
            assert!(
                (yaw1 - yaw0).abs().to_degrees() > 10.0,
                "{case}: the drag turned the camera {yaw0} → {yaw1}"
            );
            // … and the wheel zooms it.
            let d0 = app.world().resource::<CameraOrbit>().distance;
            for _ in 0..3 {
                step(&mut app, Vec2::new(1240.0, 600.0), 1.0);
            }
            let d1 = app.world().resource::<CameraOrbit>().distance;
            assert!(
                (d1 - d0).abs() > 0.3,
                "{case}: the wheel zoomed {d0} → {d1}"
            );
            // Unicorn mode (the user's report of 2026-12-26): the same
            // mouse, no button, looks up in the camera as drawn – with that
            // zoomed chase camera behind it –, by the way the pointer is
            // seen to go; no Pointer Lock (the page's comes from the
            // window's grab mode), the pointer stays visible.
            tap(&mut app, KeyCode::KeyG);
            let flying = |app: &App| app.world().resource::<ocw_ui::god::GodStatus>().flying;
            for _ in 0..100 {
                if !flying(&app) {
                    run_for(&mut app, 50);
                }
            }
            run_for(&mut app, 1000);
            assert!(flying(&app));
            step(&mut app, Vec2::new(1000.0, 600.0), 0.0);
            let pitch = |app: &mut App| {
                let mut q = app
                    .world_mut()
                    .query_filtered::<&Transform, With<ocw_render::camera::FollowCamera>>();
                q.single(app.world()).unwrap().forward().y.asin()
            };
            let a = pitch(&mut app);
            for k in 1..=20 {
                step(&mut app, Vec2::new(1000.0, 600.0 - 5.0 * k as f32), 0.0);
            }
            let up = pitch(&mut app) - a;
            let want = 100.0 * logical_per_css * ocw_ui::god::input::LOOK_RAD_PER_PX as f32;
            assert!(
                (up - want).abs() < 0.03,
                "{case}: the pointer up looked up {up}, not {want}"
            );
            let c = app.world().get::<bevy::window::CursorOptions>(win).unwrap();
            assert!(c.visible && c.grab_mode == bevy::window::CursorGrabMode::None);
        }
    }

    #[test]
    fn a_hidden_map_never_publishes_the_previous_turn_in_wild_mode() {
        let mut info = ocw_render::navi_map::NaviMapInfo {
            rect: Some([10.0, 10.0, 254.0, 330.0]),
            banner: "↱ 55 m Test Hills".into(),
            ..Default::default()
        };
        let report = |info: &ocw_render::navi_map::NaviMapInfo| {
            serde_json::from_str::<serde_json::Value>(&map_view_json(info, None, None)).unwrap()
        };
        assert_eq!(report(&info)["banner"], "↱ 55 m Test Hills");
        info.rect = None;
        assert_eq!(report(&info)["banner"], "");
        info.banner = "Wild mode".into();
        info.rect = Some([10.0, 10.0, 254.0, 330.0]);
        assert_eq!(report(&info)["banner"], "Wild mode");
    }

    /// `window.ocw.hudMap()` (spec 3.2 Q1, Q7): the map's box, whether it
    /// flies with the unicorn and its centre, the workout panel's box.
    #[test]
    fn the_map_json_has_the_flight_and_the_workout_panel() {
        let info = ocw_render::navi_map::NaviMapInfo {
            rect: Some([1000.0, 400.0, 254.0, 330.0]),
            flight: true,
            centre: [12.5, -40.0],
            ..Default::default()
        };
        let none: serde_json::Value =
            serde_json::from_str(&map_view_json(&info, None, None)).unwrap();
        assert_eq!(none["shown"], true);
        assert_eq!(none["flight"], true);
        assert_eq!(none["centre"], serde_json::json!([12.5, -40.0]));
        assert!(none["workout"].is_null());
        // The row over the screen.
        let navi = ocw_render::navi_screens::NaviShown {
            top: ocw_render::navi_unit::TopRow {
                title: "MAP 1/5".into(),
                clock: "☼ 14:00".into(),
                lights: ocw_render::navi_unit::Lights::at(Some(0.05)),
            },
            ..Default::default()
        };
        let top: serde_json::Value =
            serde_json::from_str(&map_view_json(&info, Some(&navi), None)).unwrap();
        assert_eq!(top["title"], "MAP 1/5");
        assert_eq!(top["clock"], "☼ 14:00");
        assert_eq!(top["lights"], 3);
        let w = ocw_render::workout::WorkoutPanelInfo {
            screen: Some([12.0, 200.0, 320.0, 190.0]),
            ..Default::default()
        };
        let v: serde_json::Value =
            serde_json::from_str(&map_view_json(&info, None, Some(&w))).unwrap();
        assert_eq!(v["workout"], serde_json::json!([12.0, 200.0, 320.0, 190.0]));
        assert_eq!(v["workout_compact"], false);
        // The slim bar in the navi's place (an upright phone).
        assert!(v["bar"].is_null());
        let info = ocw_render::navi_map::NaviMapInfo {
            bar: Some(ocw_render::navi_map::NaviBar {
                screen: [250.0, 700.0, 170.0, 38.0],
                fit: ocw_render::navi_bar::BarFit {
                    rect: Rect::new(314.0, 806.0, 528.0, 854.0),
                    cells: 3,
                },
            }),
            ..Default::default()
        };
        let b: serde_json::Value = serde_json::from_str(&map_view_json(&info, None, None)).unwrap();
        assert_eq!(b["shown"], false);
        assert_eq!(b["bar"], serde_json::json!([250.0, 700.0, 170.0, 38.0]));
    }

    /// The browser's session and UI without a window: the menu by keys,
    /// the downloads into a list.
    fn app(log: DownloadLog) -> App {
        app_with(log, SessionConfig::default())
    }

    fn app_with(log: DownloadLog, config: SessionConfig) -> App {
        let mut app = App::new();
        // No InputPlugin: the tests press keys between the frames (its
        // PreUpdate would clear them first).
        app.add_plugins((MinimalPlugins, ConsoleCorePlugin))
            .init_resource::<ButtonInput<KeyCode>>()
            .insert_resource(Time::<Fixed>::from_hz(f64::from(ocw_core::SIM_TICK_HZ)))
            .insert_resource(RideView::new(ocw_world::Route::test_hills()))
            .insert_resource(Downloads::logged(log))
            .add_plugins(crate::plugin::WebSessionPlugin { config })
            .add_plugins((crate::settings::WebSettingsPlugin, WebUiPlugin::default()));
        app.update();
        app
    }

    /// `ride.roundabout_exit` (spec 2.2.1 *Off the roundabout*) through the
    /// plugins the page itself runs: the choice the page starts with goes
    /// with the hello to the server's rider, and the menu's line reaches
    /// them during the ride.
    #[test]
    fn the_roundabout_setting_reaches_the_server_rider() {
        use ocw_world::network::ring::RingExit;
        fn on_server(app: &App) -> Option<RingExit> {
            let s = &app.world().resource::<crate::plugin::Session>().0;
            let crate::session::ServerLink::Local(server) = &s.server else {
                panic!("the page's own server");
            };
            let id = s.client.rider_id()?;
            server.server().session().roundabout_exit(id)
        }
        let config = SessionConfig {
            roundabout_exit: RingExit::First,
            ..SessionConfig::default()
        };
        let mut app = app_with(DownloadLog::default(), config.clone());
        // A free ride, as a world's (`WebSession::start`).
        let net = std::sync::Arc::new(ocw_world::plan::test_grid());
        let start = ocw_sim::FreeRideStart {
            edge: 0,
            offset_m: 20.0,
            forward: true,
        };
        let client =
            ocw_client::client::ClientCore::free_ride(net.clone(), "Ada Rider", Default::default());
        let session = crate::session::WebSession::start(
            ocw_server::Course::FreeRide { net, start },
            client,
            &config,
            None,
        );
        app.insert_resource(crate::plugin::Session(session));
        run_for(&mut app, 300);
        assert_eq!(on_server(&app), Some(RingExit::First), "from the start");
        for exit in [RingExit::Random, RingExit::Straight, RingExit::MainRoad] {
            console(&mut app, &format!("set ride.roundabout_exit {}", exit.id()));
            run_for(&mut app, 200);
            assert_eq!(on_server(&app), Some(exit));
        }
    }

    /// Spec 3.40: Tab completion with the shared value providers (the
    /// browser has the desktop's `weather`, `time`, `set`), and the GPS
    /// position of a route with a geographic origin (`?origin=`).
    #[test]
    fn tab_completion_and_the_gps_position_in_the_browser() {
        let config = SessionConfig {
            route: ocw_world::Route::test_hills().with_geo_origin((47.13996, 9.52151)),
            ..SessionConfig::default()
        };
        let mut app = app_with(DownloadLog::default(), config);
        run_for(&mut app, 600);
        let tab = |app: &mut App, line: &str| {
            app.world_mut()
                .resource_mut::<ConsoleState>()
                .set_input(line);
            ocw_render::console::tab_complete(app.world_mut(), line.len(), false);
            app.update();
            let s = app.world().resource::<ConsoleState>();
            (s.input().to_owned(), s.candidates().0.to_vec())
        };
        assert_eq!(tab(&mut app, "weather thunder").0, "weather thunderstorm ");
        assert_eq!(tab(&mut app, "time golden").0, "time golden-hour ");
        assert_eq!(tab(&mut app, "set display.gp").0, "set display.gps ");
        assert_eq!(tab(&mut app, "set display.gps o").1, ["off", "on"]);
        assert_eq!(tab(&mut app, "rider.g").0, "rider.gps ");
        // Dev commands run on the browser's local server: offered.
        assert_eq!(tab(&mut app, "telep").0, "teleport ");
        let json: serde_json::Value = serde_json::from_str(&console_view_json(
            app.world().resource::<ConsoleState>(),
            None,
        ))
        .unwrap();
        assert_eq!(json["input"], "teleport ");
        // The GPS position: in the view and from `rider.gps`.
        let (lat, lon, _) = app.world().resource::<RideView>().position.expect("GPS");
        assert!((lat - 47.14).abs() < 0.05 && (lon - 9.52).abs() < 0.05);
        let out = console(&mut app, "rider.gps");
        assert!(out.contains("° N") && out.contains("° E"), "{out}");
    }

    /// `ms` of frames, 10 ms each: on a busy machine, where one frame can
    /// take longer than all of them should, still every frame.
    fn run_for(app: &mut App, ms: u64) {
        let start = std::time::Instant::now();
        let mut frames = 0;
        while frames < ms / 10 || start.elapsed() < std::time::Duration::from_millis(ms) {
            frames += 1;
            app.update();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    fn tap(app: &mut App, key: KeyCode) {
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(key);
        app.update();
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.release(key);
        keys.clear();
        app.update();
    }

    fn view(app: &App) -> MenuView {
        app.world().resource::<MenuView>().clone()
    }

    /// Whether the menu's page lists a row starting with `prefix`, on any
    /// of its pages (Where to ride's places come first, spec 4.7.5 E6).
    fn listed(app: &App, prefix: &str) -> bool {
        app.world()
            .resource::<ocw_ui::menu::MenuState>()
            .menu
            .all_rows()
            .iter()
            .any(|r| r.label.starts_with(prefix))
    }

    /// Moves the menu's focus to item `i` (↑ / ↓).
    fn focus_at(app: &mut App, i: usize) {
        for _ in 0..30 {
            let f = app
                .world()
                .resource::<ocw_ui::menu::MenuState>()
                .menu
                .focus();
            if f == i {
                return;
            }
            tap(
                app,
                if f < i {
                    KeyCode::ArrowDown
                } else {
                    KeyCode::ArrowUp
                },
            );
        }
        panic!("the focus did not reach item {i}");
    }

    /// Turns the menu's pages (its Next item) until a row starting with
    /// `prefix` shows: its index among the items.
    fn reveal(app: &mut App, prefix: &str) -> usize {
        for _ in 0..10 {
            let items = view(app).items;
            if let Some(i) = items.iter().position(|i| i.starts_with(prefix)) {
                return i;
            }
            let next = items
                .iter()
                .position(|i| i.starts_with("Next ("))
                .unwrap_or_else(|| panic!("{prefix} not listed: {items:?}"));
            focus_at(app, next);
            tap(app, KeyCode::Enter);
        }
        panic!("{prefix} not on the menu's pages")
    }

    fn console(app: &mut App, line: &str) -> String {
        app.world_mut().resource_mut::<ConsoleState>().queue(line);
        app.update();
        app.update();
        app.world().resource::<ConsoleState>().log().join("\n")
    }

    /// S in the browser (spec §2.8.1 *Where an S recording is written*):
    /// it records; its stop writes the FIT file – into its own folder of
    /// the activities folder the rider chose, or as a download named
    /// `OCW <date> <time> <place>.fit` – and the notice says where; a
    /// second recording on this page that day gets ` 2`; a photo while it
    /// runs goes into its folder; `ride.save` stops a running one.
    #[test]
    fn the_strava_key_records_into_the_activities_folder() {
        // Without a folder: downloads.
        let log = DownloadLog::default();
        let mut app = app(log.clone());
        run_for(&mut app, 200);
        assert_eq!(app.world().resource::<RideView>().strava_message, None);
        tap(&mut app, KeyCode::KeyS);
        assert!(
            app.world().resource::<RideView>().strava_s.is_some(),
            "recording"
        );
        let start = app
            .world()
            .resource::<RideView>()
            .strava_message
            .clone()
            .unwrap();
        assert!(start.contains("started"), "{start}");
        run_for(&mut app, 2300);
        tap(&mut app, KeyCode::KeyS);
        assert_eq!(app.world().resource::<RideView>().strava_s, None);
        let notice = app
            .world()
            .resource::<RideView>()
            .strava_message
            .clone()
            .unwrap();
        assert!(
            notice.starts_with("Strava recording saved to your downloads as OCW 20"),
            "{notice}"
        );
        let downloads = log.lock().unwrap().clone();
        let fit = downloads
            .iter()
            .find(|d| d.0.ends_with(".fit"))
            .expect("the FIT download");
        // `OCW YYYY-MM-DD HH-MM <place>.fit`, the place from the route.
        let route = ocw_ui::client(app.world())
            .unwrap()
            .course_name()
            .to_string();
        assert!(
            fit.0.starts_with("OCW 20") && fit.0.ends_with(&format!(" {route}.fit")),
            "{}",
            fit.0
        );
        assert!(!fit.0.contains('/'));
        assert_eq!(fit.1, "application/vnd.ant.fit");
        assert_eq!(ocw_fit::crc16(0, &fit.2), 0, "a valid FIT file");

        // With the activities folder chosen: its own folder in it.
        let written = DownloadLog::default();
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, ConsoleCorePlugin))
            .init_resource::<ButtonInput<KeyCode>>()
            .insert_resource(Time::<Fixed>::from_hz(f64::from(ocw_core::SIM_TICK_HZ)))
            .insert_resource(RideView::new(ocw_world::Route::test_hills()))
            .insert_resource(Downloads::logged(DownloadLog::default()))
            .insert_resource(crate::strava::ActivitySaver::folder_log(
                "OCW",
                written.clone(),
            ))
            .add_plugins(crate::plugin::WebSessionPlugin {
                config: SessionConfig::default(),
            })
            .add_plugins((crate::settings::WebSettingsPlugin, WebUiPlugin::default()));
        app.update();
        run_for(&mut app, 200);
        let out = console(&mut app, "strava.record start");
        assert!(out.contains("it goes to OCW/20"), "{out}");
        // A photo while it runs: into the recording's folder.
        let photo = crate::strava::photo_path(app.world_mut()).unwrap();
        let folder = app
            .world()
            .resource::<crate::strava::WebStrava>()
            .target
            .clone()
            .unwrap();
        assert_eq!(photo, folder.rel(&folder.photo_name(1)));
        assert!(photo.ends_with(" photo 1.jpg"));
        run_for(&mut app, 2300);
        let out = console(&mut app, "strava.record stop");
        assert!(
            out.contains(&format!("Strava recording: Saved to OCW/{}", folder.folder)),
            "{out}"
        );
        let notice = app
            .world()
            .resource::<RideView>()
            .strava_message
            .clone()
            .unwrap();
        assert!(
            notice.starts_with(&format!("Strava recording saved to OCW/{}:", folder.folder)),
            "{notice}"
        );
        let w = written.lock().unwrap().clone();
        assert_eq!(w.len(), 1);
        assert_eq!(w[0].0, folder.rel(&folder.fit_name()));
        // A second recording that day: ` 2`; the ride's end writes it.
        console(&mut app, "strava.record start");
        let second = app
            .world()
            .resource::<crate::strava::WebStrava>()
            .target
            .clone()
            .unwrap();
        assert_eq!(second.folder, format!("{} 2", folder.folder));
        run_for(&mut app, 2300);
        console(&mut app, "ride.save");
        assert!(
            !app.world()
                .resource::<crate::strava::WebStrava>()
                .rec
                .is_recording()
        );
        let w = written.lock().unwrap().clone();
        assert_eq!(
            w.len(),
            2,
            "{:?}",
            w.iter().map(|x| &x.0).collect::<Vec<_>>()
        );
        assert!(w[1].0.starts_with(&format!("{}/OCW ", second.folder)));
        assert!(console(&mut app, "activities.folder").contains("goes to the folder OCW"));
    }

    #[test]
    fn the_browser_rides_with_the_desktops_menu() {
        let log = DownloadLog::default();
        let mut app = app(log.clone());
        run_for(&mut app, 600);
        // The sky and the weather from the shared machines.
        let rv = app.world().resource::<RideView>();
        assert!(rv.sky.is_some(), "the shared time machine");
        assert!(rv.weather.is_some(), "the shared weather");
        // Esc: the menu; World → Weather → the weather machine.
        tap(&mut app, KeyCode::Escape);
        assert_eq!(view(&app).title, "Open Cycling World");
        tap(&mut app, KeyCode::ArrowDown);
        tap(&mut app, KeyCode::ArrowDown);
        tap(&mut app, KeyCode::Enter);
        let v = view(&app);
        assert_eq!(v.title, "World");
        // Where to ride (spec 3.2.1, 4.7.5 E6) as on the desktop.
        assert_eq!(v.items[0], "Where to ride:  Test Hills");
        assert!(v.items[1].starts_with("Routes:"), "{:?}", v.items);
        assert!(v.items[2].starts_with("Time:"), "{:?}", v.items);
        assert!(v.items[3].starts_with("Weather:"), "{:?}", v.items);
        // Traffic next to Time and Weather (spec 3.4.2 Q1).
        assert!(v.items[4].starts_with("Traffic:  "), "{:?}", v.items);
        for _ in 0..3 {
            tap(&mut app, KeyCode::ArrowDown);
        }
        tap(&mut app, KeyCode::Enter);
        let v = view(&app);
        assert_eq!(v.title, "Weather machine");
        assert!(v.status.ends_with("set by you"), "{}", v.status);
        // Presets → hail: the server's weather changes.
        tap(&mut app, KeyCode::ArrowDown);
        tap(&mut app, KeyCode::ArrowDown);
        tap(&mut app, KeyCode::Enter);
        assert_eq!(view(&app).title, "Weather presets");
        tap(&mut app, KeyCode::ArrowRight);
        tap(&mut app, KeyCode::ArrowRight);
        tap(&mut app, KeyCode::ArrowDown);
        tap(&mut app, KeyCode::ArrowDown);
        tap(&mut app, KeyCode::Enter);
        run_for(&mut app, 300);
        let w = app.world().resource::<ocw_ui::weather::WeatherMenu>();
        // At the place's temperature (spec 14 Phase 9, 9K).
        assert_eq!(
            w.target.map(|t| t.0),
            ocw_weather::presets::preset("hail")
                .zip(w.target)
                .map(|(p, t)| p.with_temperature(t.0.temperature_c)),
            "{w:?}"
        );
        // Close; the rider list (Navi) knows the bots.
        for _ in 0..4 {
            tap(&mut app, KeyCode::Escape);
        }
        assert!(!view(&app).open);
        console(&mut app, "menu open");
        for _ in 0..4 {
            tap(&mut app, KeyCode::ArrowDown);
        }
        tap(&mut app, KeyCode::Enter);
        assert_eq!(view(&app).title, "Navi");
        assert_eq!(
            view(&app).items,
            ["Routes", "Training history", "Riders in this ride", "Back"]
        );
        tap(&mut app, KeyCode::ArrowDown);
        tap(&mut app, KeyCode::ArrowDown);
        tap(&mut app, KeyCode::Enter);
        let v = view(&app);
        assert_eq!(v.title, "Riders in this ride");
        assert!(v.status.starts_with("6 riders"), "{}", v.status);
        // Ride → Workouts: the bundled examples.
        console(&mut app, "menu close");
        console(&mut app, "menu open");
        tap(&mut app, KeyCode::ArrowDown);
        tap(&mut app, KeyCode::Enter);
        assert_eq!(view(&app).title, "Ride");
        assert!(!view(&app).items.iter().any(|i| i == "Restart"));
        for _ in 0..1 {
            tap(&mut app, KeyCode::ArrowDown);
        }
        tap(&mut app, KeyCode::Enter);
        let v = view(&app);
        assert_eq!(v.title, "Workouts");
        assert!(v.items[0].ends_with("example"), "{:?}", v.items);
        assert_eq!(log.lock().unwrap().len(), 0);
    }

    /// The page of a free ride from (lat, lon) on `site`'s earth.
    fn page_of(site: &Site, lat: f64, lon: f64) -> String {
        let spec = site.spec().replace(':', "%3A").replace('/', "%2F");
        format!("?world={spec}%23{lat:.6}%2C{lon:.6}&free=1")
    }

    /// World → Where to ride in the browser (spec 4.7.5 E6 part 2, 11.4.3
    /// T4), as on the desktop: one world – no world rows, no Download
    /// worlds; offline the retry row; once the built map's list is there
    /// a featured place (its region as a hint, never the world's title)
    /// asks first, then opens the page riding from the road nearest it.
    #[test]
    fn where_to_ride_lists_places_not_worlds_in_the_browser() {
        let blocks = [
            "32N/432/5392/16",
            "32N/448/5392/16",
            "32N/432/5408/16",
            "32N/448/5408/16",
        ];
        let site = Site::earth(&[Region::new("Black Forest", &blocks)]);
        let mut app = app(DownloadLog::default());
        app.insert_resource(ocw_ui::world_list::offline_source(
            "https://files.invalid/worlds/catalogue.json",
            open_world,
        ));
        console(&mut app, "menu worlds");
        run_for(&mut app, 50);
        let v = view(&app);
        assert_eq!(v.title, "Where to ride");
        // Where to ride's places (spec 4.7.5 E6), Download for offline;
        // no worlds (E6 part 2).
        assert_eq!(v.items[0], "Search places:  type a place");
        assert!(listed(&app, ocw_client::menu::offline_area::ENTRY));
        assert!(!listed(&app, "Download worlds"));
        assert!(!listed(&app, "No world"));
        let at = reveal(&mut app, ocw_client::menu::streamed::UNREACHABLE);
        app.insert_resource(ocw_ui::world_list::memory_source(
            "https://files.invalid/worlds/catalogue.json",
            site.files.clone(),
            open_world,
        ));
        // The retry row.
        focus_at(&mut app, at);
        tap(&mut app, KeyCode::Enter);
        run_for(&mut app, 50);
        assert!(!listed(&app, "Earth"));
        assert!(!listed(&app, ocw_client::menu::streamed::UNREACHABLE));
        let at = reveal(&mut app, ocw_client::menu::places::FEATURED);
        focus_at(&mut app, at);
        tap(&mut app, KeyCode::Enter);
        run_for(&mut app, 5);
        assert_eq!(view(&app).title, "Featured places");
        let at = reveal(&mut app, "Baden-Baden");
        assert_eq!(view(&app).items[at], "Baden-Baden:  Black Forest north");
        focus_at(&mut app, at);
        tap(&mut app, KeyCode::Enter);
        assert_eq!(view(&app).title, "Change the ride?");
        // *Ride now* has the focus.
        tap(&mut app, KeyCode::Enter);
        run_for(&mut app, 50);
        let opened = &app.world().resource::<OpenedPages>().0;
        assert_eq!(opened, &[page_of(&site, 48.7606, 8.2398)]);
    }

    /// Spec 3.2.1 *Start point on the globe* in the browser (11.4.3 T4),
    /// as on the desktop: a point picked inside the server's zone gives
    /// *Ride from here*, which asks and then opens the page of that world
    /// starting at the point (`…#LAT,LON`, the road nearest it); a point
    /// outside is *Not built yet*.
    #[test]
    fn change_world_rides_from_a_point_picked_on_the_globe_in_the_browser() {
        use ocw_client::menu::streamed::{NOT_BUILT, RIDE_FROM_HERE};
        let site = Site::earth(&[Region::new("Black Forest", &["32N/448/5408/16"])]);
        let mut app = app(DownloadLog::default());
        app.insert_resource(ocw_ui::world_list::memory_source(
            "https://files.invalid/worlds/catalogue.json",
            site.files.clone(),
            open_world,
        ));
        console(&mut app, "menu worlds");
        run_for(&mut app, 50);
        // The list has come (one world: no row of it, 4.7.5 E6 part 2).
        assert!(matches!(
            app.world()
                .resource::<ocw_ui::world_list::StreamedWorldsMenu>()
                .0
                .state,
            ocw_client::menu::streamed::ListState::Loaded(_)
        ));
        assert!(!listed(&app, "Earth"));
        assert_eq!(
            app.world().resource::<ocw_ui::globe::GlobeView>().purpose,
            ocw_ui::globe::GlobePurpose::StartPoint
        );
        console(&mut app, "world.pick 48.86 2.35");
        let v = view(&app);
        // A pick's rows come first (spec 4.7.5 E6).
        assert!(v.items[0].starts_with(NOT_BUILT), "{:?}", v.items);
        let (lat, lon) = (48.8464, 8.3557);
        console(&mut app, &format!("world.pick {lat} {lon}"));
        let v = view(&app);
        let at = v
            .items
            .iter()
            .position(|i| i.starts_with(RIDE_FROM_HERE))
            .unwrap_or_else(|| panic!("{:?}", v.items));
        focus_at(&mut app, at);
        tap(&mut app, KeyCode::Enter);
        assert_eq!(view(&app).title, "Change the ride?");
        // *Ride now* has the focus.
        tap(&mut app, KeyCode::Enter);
        run_for(&mut app, 50);
        assert_eq!(
            app.world().resource::<OpenedPages>().0,
            [page_of(&site, lat, lon)]
        );
    }

    /// Riding with others at a picked place in the browser (spec 3.2.1,
    /// 11.4.3 T4): a room of the page's server is open near the pick – the
    /// first row opens the page that joins it from there, and that page's
    /// options put the place into the hello; when the room is gone by
    /// then, the page offers the ride alone.
    #[test]
    fn a_pick_near_a_room_opens_the_page_that_joins_it() {
        use ocw_client::menu::rooms::{ALONE, WITH_OTHERS};
        let site = Site::earth(&[Region::new("Black Forest", &["32N/448/5408/16"])]);
        let frame = ocw_world::geo::UtmFrame {
            zone: ocw_world::geo::UtmZone::parse("32N").unwrap(),
            easting0: 454_000.0,
            northing0: 5_414_000.0,
        };
        let (lat, lon) = frame.unproject([-1250.0, 3400.0]);
        let (rlat, rlon) = frame.unproject([-1250.0, 1400.0]);
        let mut app = app(DownloadLog::default());
        app.insert_resource(ocw_ui::world_list::memory_source(
            "https://files.invalid/worlds/catalogue.json",
            site.files.clone(),
            open_world,
        ));
        let mut rooms = rooms_source(Some("https://ride.invalid/join.json".into()));
        rooms.fetch = std::sync::Arc::new(move |url, inbox| {
            let ride = format!(
                r#""earth_version": "2026.12.21.3", "riders": 3, "any_start": true,
                   "start": {{"lat": {rlat}, "lon": {rlon}}}"#
            );
            let server = format!(
                r#""webtransport": "https://203.0.113.7:47801", "cert_hashes": ["{}"]"#,
                "ab".repeat(32)
            );
            let body = if url.ends_with("?room=tuesday") {
                format!(r#"{{{server}, "room": "tuesday", {ride}}}"#)
            } else {
                format!(
                    r#"{{{server}, "rooms": [{{"id": "tuesday", "title": "Tuesday ride", "state": "open", {ride}}}]}}"#
                )
            };
            *inbox.lock().unwrap() = Some(Ok((200, body)));
        });
        app.insert_resource(rooms);
        console(&mut app, "menu worlds");
        run_for(&mut app, 50);
        console(&mut app, &format!("world.pick {lat} {lon}"));
        let v = view(&app);
        let at = |l: &str| v.items.iter().position(|i| i.starts_with(l));
        let (with, alone) = (at(WITH_OTHERS).unwrap(), at(ALONE).unwrap());
        assert_eq!(alone, with + 1, "{:?}", v.items);
        assert!(
            v.items[with].contains("Tuesday ride, 3 riders, 2.0 km"),
            "{:?}",
            v.items
        );
        focus_at(&mut app, with);
        tap(&mut app, KeyCode::Enter);
        assert_eq!(view(&app).title, "Change the ride?");
        tap(&mut app, KeyCode::Enter);
        run_for(&mut app, 50);
        let opened = app.world().resource::<OpenedPages>().0.clone();
        assert_eq!(opened.len(), 1, "{opened:?}");
        assert!(
            opened[0].starts_with(&format!(
                "?together=1&room=tuesday&pick={lat:.6},{lon:.6}&alone="
            )),
            "{opened:?}"
        );
        // The page (index.html adds the server and the world it names).
        let page = format!(
            "{}&server=https%3A%2F%2F203.0.113.7%3A47801&cert-hash={}&world=https%3A%2F%2Ffiles.invalid%2Fworlds%2Fearth%2Fversions%2F2026.12.21.3.json%23{rlat:.6},{rlon:.6}",
            opened[0],
            "ab".repeat(32)
        );
        let (config, warnings) = crate::parse_query(&page, true);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(config.room.as_deref(), Some("tuesday"));
        let (a, b) = config.start_at.unwrap();
        assert!((a - lat).abs() < 1e-5 && (b - lon).abs() < 1e-5);
        let w = config.world.unwrap();
        assert_eq!(w.lean_places(true).unwrap().len(), 2, "start and place");
        // The ride alone, should the room be gone.
        let link = alone_link(&page);
        assert!(
            link.contains(&format!("{lat:.6}%2C{lon:.6}&amp;free=1")) && link.contains(ALONE),
            "{link}"
        );
        assert!(
            !link.contains("room=") && !link.contains("server="),
            "{link}"
        );
        assert_eq!(alone_link("?together=1&room=tuesday"), "");
        // Leaving takes the place along with the room.
        let left = crate::leave_query(&page);
        for k in ["pick=", "alone=", "room=", "together="] {
            assert!(!left.contains(k), "{left}");
        }
    }

    /// Unicorn mode in the browser (spec §14 Phase 13 G5): World →
    /// Unicorn mode flies on the page's local server, the riding keys do
    /// nothing in flight (↓ would stop the trainer), the HUD's flight view
    /// with the inspection, `window.ocw.god()`'s JSON, G lands.
    #[test]
    fn unicorn_mode_flies_from_the_world_page() {
        let mut app = app(DownloadLog::default());
        run_for(&mut app, 600);
        tap(&mut app, KeyCode::Escape);
        tap(&mut app, KeyCode::ArrowDown);
        tap(&mut app, KeyCode::ArrowDown);
        tap(&mut app, KeyCode::Enter);
        let v = view(&app);
        assert_eq!(v.title, "World");
        let at = v
            .items
            .iter()
            .position(|i| i.starts_with(ocw_ui::god::MENU_NAME))
            .unwrap_or_else(|| panic!("{:?}", v.items));
        for _ in 0..at {
            tap(&mut app, KeyCode::ArrowDown);
        }
        tap(&mut app, KeyCode::Enter);
        console(&mut app, "menu close");
        let flying = |app: &App| app.world().resource::<ocw_ui::god::GodStatus>().flying;
        let start = std::time::Instant::now();
        while !flying(&app) && start.elapsed() < std::time::Duration::from_secs(5) {
            run_for(&mut app, 50);
        }
        assert!(flying(&app), "{}", console(&mut app, "god status"));
        let power = app.world().resource::<Session>().0.power_w();
        tap(&mut app, KeyCode::ArrowDown);
        run_for(&mut app, 300);
        assert_eq!(
            app.world().resource::<Session>().0.power_w(),
            power,
            "↓ flies slower, it does not stop the trainer"
        );
        let rv = app.world().resource::<RideView>();
        let f = rv.flight.as_ref().expect("the flight view");
        assert!(f.keys.contains("+/-: climb/descend"), "{}", f.keys);
        assert!(
            f.panel.iter().any(|l| l.starts_with("Position x")),
            "{:?}",
            f.panel
        );
        let json = crate::god::flight_json(app.world().resource::<ocw_ui::god::GodStatus>(), rv);
        let j: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(j["flying"], true);
        assert!(j["pos"][1].as_f64().is_some());
        tap(&mut app, KeyCode::KeyG);
        let start = std::time::Instant::now();
        while app.world().resource::<ocw_ui::god::GodStatus>().active
            && start.elapsed() < std::time::Duration::from_secs(8)
        {
            run_for(&mut app, 50);
        }
        assert!(!app.world().resource::<ocw_ui::god::GodStatus>().active);
        assert!(app.world().resource::<RideView>().flight.is_none());
    }

    /// Spec §2.11 Q3: the browser's photos go through the photo saver –
    /// the chosen folder (the page) or a download – and the preview's
    /// caption says which.
    #[test]
    fn photos_are_saved_with_their_caption() {
        assert_eq!(
            day_path(1_795_044_600, 0, "OCW-a.jpg"),
            "2026-11-18/OCW-a.jpg"
        );
        assert_eq!(day_path(1_795_044_600, 3600, "x.jpg"), "2026-11-19/x.jpg");
        // With the activities folder: into the day's folder there.
        let written = DownloadLog::default();
        let p = PhotoSaver::over(crate::strava::ActivitySaver::folder_log(
            "OCW",
            written.clone(),
        ));
        let went = (p.0)("OCW-a.jpg", "image/jpeg", vec![1]);
        let path = written.lock().unwrap()[0].0.clone();
        assert!(
            path.starts_with("20") && path.ends_with("/OCW-a.jpg"),
            "{path}"
        );
        assert_eq!(went, format!("Saved to OCW/{}", &path[..10]));
        let log = DownloadLog::default();
        let mut app = app(log.clone());
        app.update();
        let sink = app.world().resource::<ShotSink>().clone();
        let went = (sink.0)("OCW-2026-11-17_10-00-00.jpg", vec![0xff, 0xd8]);
        assert_eq!(went, "Downloaded OCW-2026-11-17_10-00-00.jpg");
        let downloads = log.lock().unwrap().clone();
        assert_eq!(downloads.len(), 1);
        assert_eq!(
            (downloads[0].0.as_str(), downloads[0].1.as_str()),
            ("OCW-2026-11-17_10-00-00.jpg", "image/jpeg")
        );
        // The ride photographer is allowed in the browser now.
        assert!(
            app.world()
                .resource::<ocw_ui::photographer::RidePhotographer>()
                .allowed
        );
        assert!(console(&mut app, "activities.folder").contains("are downloads"));
    }

    #[test]
    fn the_rides_fit_file_is_a_download() {
        let log = DownloadLog::default();
        let mut app = app(log.clone());
        let early = console(&mut app, "ride.save");
        assert!(early.contains("nothing to save yet"), "{early}");
        run_for(&mut app, 2300);
        // Captures → Download this ride (FIT), with the keyboard.
        tap(&mut app, KeyCode::Escape);
        tap(&mut app, KeyCode::ArrowUp);
        tap(&mut app, KeyCode::Enter);
        assert_eq!(view(&app).title, "Captures");
        tap(&mut app, KeyCode::ArrowDown);
        tap(&mut app, KeyCode::ArrowDown);
        tap(&mut app, KeyCode::Enter);
        app.update();
        let downloads = log.lock().unwrap().clone();
        // The test route has no GPS projection: no positions, so no GPX
        // (the export test in `fitstore` covers the GPX download).
        assert_eq!(
            downloads.len(),
            1,
            "{:?}",
            app.world().resource::<ConsoleState>().log()
        );
        let (name, mime, bytes) = &downloads[0];
        assert!(
            name.starts_with("ocw-ride-") && name.ends_with(".fit"),
            "{name}"
        );
        assert_eq!(mime, "application/vnd.ant.fit");
        assert_eq!(&bytes[8..12], b".FIT");
        assert_eq!(ocw_fit::crc16(0, bytes), 0);
        // Video and the real screenshot need the page.
        let out = console(&mut app, "video start");
        assert!(
            out.contains("no video recorder outside the browser"),
            "{out}"
        );
    }

    /// The simple Strava upload in the browser (spec 2.8.1 *Simple
    /// upload*, Q6): only a ride's Strava recordings (S … S) go to
    /// Strava, never the whole ride. A saved ride with one has the row; it
    /// downloads the recording's FIT file under its name, opens Strava's
    /// upload page in a new tab and shows the steps on the page and in the
    /// HUD; the mark stays in the history. A ride without one has no
    /// upload, only the line to press S.
    #[test]
    fn a_rides_strava_recording_is_uploaded_in_a_new_tab() {
        let log = DownloadLog::default();
        let tabs = Arc::new(Mutex::new(Vec::<String>::new()));
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, ConsoleCorePlugin))
            .init_resource::<ButtonInput<KeyCode>>()
            .insert_resource(Time::<Fixed>::from_hz(f64::from(ocw_core::SIM_TICK_HZ)))
            .insert_resource(RideView::new(ocw_world::Route::test_hills()))
            .insert_resource(Downloads::logged(log.clone()))
            .insert_resource(Tabs::logged(tabs.clone()))
            .add_plugins(crate::plugin::WebSessionPlugin {
                config: SessionConfig::default(),
            })
            .add_plugins((crate::settings::WebSettingsPlugin, WebUiPlugin::default()));
        app.update();
        run_for(&mut app, 1200);
        assert!(console(&mut app, "strava.record start").contains("started"));
        run_for(&mut app, 2300);
        assert!(console(&mut app, "strava.record stop").contains("Strava recording"));
        let recording = log.lock().unwrap()[0].clone();
        assert!(recording.0.starts_with("OCW 20") && recording.0.ends_with(".fit"));
        run_for(&mut app, 300);
        let out = console(&mut app, "ride.save");
        assert!(out.contains("ride saved"), "{out}");
        // The ride's page: the upload row (its recording) and the mark.
        let info = ocw_ui::history::info(app.world());
        assert!(!info.strava_api);
        let page = ocw_client::menu::pages::Page::HistoryRide(0);
        let rows = ocw_client::menu::history::rows(page, &info);
        let up = rows
            .iter()
            .find(|r| r.label == ocw_client::menu::history::UPLOAD_LABEL)
            .expect("the upload row");
        assert_eq!(up.value.as_deref(), Some("your Strava recording"));
        assert_eq!(
            up.confirm,
            Some(ocw_client::menu::pages::Activate::Command(
                "strava.upload-manual 1".into()
            ))
        );
        // No API upload in the browser (spec 2.8.1): its state says so.
        let state = rows
            .iter()
            .find(|r| r.label == ocw_client::menu::history::STRAVA_ROW)
            .expect("the state row");
        assert_eq!(
            state.value.as_deref(),
            Some(ocw_client::menu::history::IN_BROWSER_LABEL)
        );
        let before = log.lock().unwrap().len();
        let out = console(&mut app, "strava.upload-manual 1");
        assert!(out.contains("Strava opens in a new tab"), "{out}");
        assert_eq!(
            *tabs.lock().unwrap(),
            vec![ocw_client::strava::UPLOAD_PAGE.to_string()]
        );
        let downloads = log.lock().unwrap().clone();
        assert_eq!(downloads.len(), before + 1, "the recording only");
        let (name, mime, bytes) = &downloads[before];
        assert_eq!(name, &recording.0, "the recording, not the whole ride");
        assert!(
            out.contains(name.as_str()),
            "the steps name the file: {out}"
        );
        assert_eq!(mime, "application/vnd.ant.fit");
        assert_eq!(bytes, &recording.2);
        // The HUD shows the steps (once the recording's own stop notice
        // is over: it comes first).
        assert!(
            app.world()
                .resource::<StravaNotice>()
                .0
                .as_ref()
                .is_some_and(|(m, _)| m.starts_with("Strava opens in a new tab")),
            "the HUD's upload notice"
        );
        let info = ocw_ui::history::info(app.world());
        let text = ocw_client::menu::history::text(page, &info);
        assert!(text.iter().any(|l| l.contains("Strava opens in a new tab")));
        // The mark.
        console(&mut app, "strava.mark-uploaded 1 on");
        let info = ocw_ui::history::info(app.world());
        assert!(info.history.nth_newest(0).unwrap().strava_marked);
        let rows = ocw_client::menu::history::rows(page, &info);
        assert_eq!(
            rows.iter()
                .find(|r| r.label == ocw_client::menu::history::MARK_LABEL)
                .unwrap()
                .value
                .as_deref(),
            Some("yes")
        );
        // The next ride, without S: no upload, the line to press S.
        run_for(&mut app, 2300);
        assert!(console(&mut app, "ride.save").contains("ride saved"));
        let info = ocw_ui::history::info(app.world());
        let rows = ocw_client::menu::history::rows(page, &info);
        assert!(
            !rows
                .iter()
                .any(|r| r.label == ocw_client::menu::history::UPLOAD_LABEL)
        );
        assert_eq!(
            rows.iter()
                .find(|r| r.label == ocw_client::menu::history::STRAVA_ROW)
                .unwrap()
                .value
                .as_deref(),
            Some(ocw_client::strava::NO_RECORDING)
        );
        let n = log.lock().unwrap().len();
        let out = console(&mut app, "strava.upload-manual 1");
        assert!(out.contains("no Strava recording"), "{out}");
        assert_eq!(log.lock().unwrap().len(), n, "nothing downloaded");
        assert_eq!(tabs.lock().unwrap().len(), 1, "no tab");
    }

    #[test]
    fn the_settings_pages_and_the_aids_reach_the_ride() {
        let mut app = app(DownloadLog::default());
        run_for(&mut app, 400);
        // The riding aids and damage: the shared commands on the session.
        let out = console(&mut app, "ride.proximity_cue on");
        assert!(out.contains("proximity cue on"), "{out}");
        let out = console(&mut app, "ride.damage on");
        assert!(!out.contains("error: ride.damage"), "{out}");
        run_for(&mut app, 300);
        console(&mut app, "dev.damage rider 60");
        run_for(&mut app, 300);
        assert!(
            app.world().resource::<RideView>().damage.is_some(),
            "the damage widget"
        );
        // An event from the Ride page's command.
        let out = console(&mut app, "event race --km 1 --bots 0");
        assert!(!out.contains("error: event"), "{out}");
        run_for(&mut app, 300);
        assert!(app.world().resource::<RideView>().event.is_some());
    }
}
