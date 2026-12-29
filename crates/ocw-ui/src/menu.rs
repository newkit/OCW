//! The in-game menu's Bevy glue, the same for the desktop and the browser
//! (spec §3.2.1; §14 Phase 10, B6: one menu). Esc / Start opens it over
//! the running ride. The ride never pauses: the trainer, the ride time,
//! the recording and a video keep going; while the menu is open the
//! steering falls back to autodrive and junctions take their default exit
//! (`ClientCore::hold_steering`), restored on closing.
//!
//! Input (keys, gamepads – on wasm32 the browser's Gamepad API through
//! Bevy's gilrs –, mouse and touch through `ocw_render::menu::MenuPointer`)
//! → the Bevy-free model (`ocw_client::menu::model`) → [`MenuView`] (drawn
//! by `ocw_render::menu`); menu functions run as console command lines.
//!
//! The rows of the shared pages (settings, audio, voice, time, weather,
//! the rider list) come from the shared resources; the app's own pages
//! (the desktop's world catalog, routes, rides, rider profiles, the
//! browser's world and workouts) from its [`MenuHooks`].

use bevy::input::mouse::AccumulatedMouseMotion;
use bevy::prelude::*;
use clap::{Arg, Command};
use ocw_client::menu::model::{Action, Effect, Menu, Page};
use ocw_client::menu::pages::{self as sub, AudioDevices, Row, WorldHome};
use ocw_client::riders::Riders;
use ocw_client::settings::{Settings, applies};
use ocw_client::voice::VoiceMenuInfo;
use ocw_render::RideView;
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, ConsoleState, Permission};
use ocw_render::menu::{InputContext, MenuCorePlugin, MenuPointer, MenuPointerEvent, MenuView};

use crate::controls::{self, NavRepeat};
use crate::riders_page::RiderList;
use crate::settings::UserSettings;
use crate::timemachine::TimeMachine;
use crate::weather::WeatherMenu;
use crate::{Platform, UiPlatform};

/// The voice call's state for the Voice pages (refreshed by the app's
/// voice glue).
#[derive(Resource, Debug, Clone, Default, PartialEq, Deref, DerefMut)]
pub struct VoiceMenu(pub VoiceMenuInfo);

/// The sign-in state for the Account page (spec §9.1; refreshed by the
/// app's sign-in glue).
#[derive(Resource, Debug, Clone, Default, PartialEq, Deref, DerefMut)]
pub struct AccountMenu(pub ocw_client::account::AccountInfo);

/// How the rider rides now – alone, on another server, hosting – for the
/// Ride page's items (set by the app's connection glue).
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq, Deref, DerefMut)]
pub struct MenuRideMode(pub ocw_client::menu::model::RideMode);

/// The audio outputs for the Audio page (refreshed by the app's audio
/// glue).
#[derive(Resource, Debug, Clone, Default, PartialEq, Deref, DerefMut)]
pub struct AudioDeviceMenu(pub AudioDevices);

/// Settings → Trainer → Devices (spec §3.2.1 *Devices*): the trainers and
/// sensors as the app's device layer sees them (the desktop's Bluetooth
/// scan, the browser's Web Bluetooth devices), written by the app.
#[derive(Resource, Debug, Clone, Default, PartialEq, Deref, DerefMut)]
pub struct DevicesMenu(pub ocw_client::menu::devices::DevicesInfo);

/// What the Devices pages show: the app's devices ([`DevicesMenu`]) with
/// the ride client's steering plate (Devices → Steering, spec 3.4.3).
pub fn devices_info(world: &World) -> ocw_client::menu::devices::DevicesInfo {
    let mut info = world
        .get_resource::<DevicesMenu>()
        .map(|d| d.0.clone())
        .unwrap_or_default();
    ocw_client::menu::steering::fill(
        &mut info,
        crate::client(world).map(|c| c.steerer()),
        crate::now(world),
    );
    info
}

/// What an app adds to the shared menu: its own pages.
#[derive(Resource, Clone, Copy)]
pub struct MenuHooks {
    /// The rows of the app's own pages (the desktop's world catalog,
    /// routes, rides, GPX, workouts; the browser's workouts); `None`: a
    /// shared page.
    pub rows: fn(&World, sub::Page) -> Option<Vec<Row>>,
    /// Text of a page beyond its fixed description (a data source's notice).
    pub text: fn(&World, Page) -> Vec<String>,
    /// The rider profiles (the Riders, Rider, Bike and Workshop pages).
    pub riders: for<'w> fn(&'w World) -> Option<&'w Riders>,
    /// Esc while the menu is closed: `true` if the app used it.
    pub escape: fn(&mut World) -> bool,
}

impl Default for MenuHooks {
    fn default() -> Self {
        Self {
            rows: |_, _| None,
            text: |_, _| Vec::new(),
            riders: |_| None,
            escape: |_| false,
        }
    }
}

/// The browser's own pages (and a default for tests): the world of the
/// page, the bundled workouts.
pub fn world_home(name: impl Into<String>) -> WorldHome {
    WorldHome {
        name: name.into(),
        ..WorldHome::default()
    }
}

pub struct MenuPlugin;

impl Plugin for MenuPlugin {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<MenuCorePlugin>() {
            app.add_plugins(MenuCorePlugin);
        }
        crate::configure_sets(app);
        // Rebinding, accessibility and the training history (spec §3.2.1
        // M9, §14 Phase 7): pages of this menu.
        if !app.is_plugin_added::<crate::bindings::BindingsPlugin>() {
            app.add_plugins(crate::bindings::BindingsPlugin);
        }
        if !app.is_plugin_added::<crate::access::AccessPlugin>() {
            app.add_plugins(crate::access::AccessPlugin);
        }
        if !app.is_plugin_added::<crate::history::HistoryPlugin>() {
            app.add_plugins(crate::history::HistoryPlugin);
        }
        // The echo test page (spec 7.1.14).
        if !app.is_plugin_added::<crate::echo_test::EchoTestPlugin>() {
            app.add_plugins(crate::echo_test::EchoTestPlugin);
        }
        // The trust dialog and the trusted world keys (spec §4.7).
        if !app.is_plugin_added::<crate::trust::TrustPlugin>() {
            app.add_plugins(crate::trust::TrustPlugin);
        }
        // Ride → Join (spec §3.2.1, §6.2 *Join links*).
        if !app.is_plugin_added::<crate::join::JoinPlugin>() {
            app.add_plugins(crate::join::JoinPlugin);
        }
        // Workshop → Character: the side panel's live rider (spec §14
        // Phase 4, 4N *Visual editor*).
        if !app.is_plugin_added::<crate::character::CharacterEditorPlugin>() {
            app.add_plugins(crate::character::CharacterEditorPlugin);
        }
        // World → Regions (spec 4.7.4 R-2).
        if !app.is_plugin_added::<crate::regions::RegionsPlugin>() {
            app.add_plugins(crate::regions::RegionsPlugin);
        }
        // The preview of an imported GPX (spec 2.7, stages 2 and 3).
        if !app.is_plugin_added::<crate::gpx_preview::GpxPreviewPlugin>() {
            app.add_plugins(crate::gpx_preview::GpxPreviewPlugin);
        }
        crate::text_entry::build(app);
        crate::room::build(app);
        app.init_resource::<MenuState>()
            .init_resource::<VoiceMenu>()
            .init_resource::<AccountMenu>()
            .init_resource::<AudioDeviceMenu>()
            .init_resource::<DevicesMenu>()
            .init_resource::<crate::key_entry::KeyEntry>()
            .init_resource::<crate::code_entry::CodeEntry>()
            .init_resource::<MenuRideMode>()
            .add_systems(
                Update,
                (menu_input, crate::calendar::prepare, write_view)
                    .chain()
                    .after(crate::ViewExtrasSet),
            )
            .console_command(ConsoleCommand::new(
                Permission::User,
                Command::new("menu")
                    .about("Open, close or drive the in-game menu (Esc / gamepad Start)")
                    .arg(
                        Arg::new("action")
                            .value_parser([
                                "open",
                                "close",
                                "toggle",
                                "up",
                                "down",
                                "left",
                                "right",
                                "select",
                                "back",
                                "tab-next",
                                "tab-prev",
                                "workshop-page",
                                "ride",
                                "strava-waiting",
                                "strava",
                                "voice",
                                "season",
                                "bridge",
                                "ant",
                                "devices",
                                "trainer",
                                "steering",
                                "device-search",
                                "device",
                                "traffic",
                                "regions",
                                "region-downloads",
                                "worlds",
                                "places-featured",
                                "places-recent",
                                "places-near",
                                "place-info",
                                "offline-area",
                                "hr",
                                "hr-scan",
                                "hr-sensor",
                                "riders",
                                "own-rider",
                                "camera",
                                "navi",
                                "echo-test",
                                "folders",
                                "bots",
                                "gpx-import",
                                "host-route",
                                "host-gpx",
                                "host-link",
                                "routes",
                                "gpx-preview",
                                "tap",
                            ])
                            .default_value("toggle"),
                    )
                    .arg(
                        Arg::new("n")
                            .value_parser(clap::value_parser!(usize))
                            .help("ride: the training history's ride (1 = the newest); device: the Devices list's device (1 = the first); hr-sensor: the heart-rate sensor of the Discover list (1 = the first); tap: the page's item N as a tap on it (1 = the first)"),
                    ),
                |world, m| {
                    // `menu hr-sensor N`: the N-th heart-rate sensor's index
                    // in the Devices list.
                    let hr_n = m.get_one::<usize>("n").copied().unwrap_or(1).max(1) - 1;
                    let hr_at = world.get_resource::<DevicesMenu>().and_then(|d| {
                        ocw_client::menu::heart_rate::sensors(&d.0).get(hr_n).copied()
                    });
                    let over = crate::workshop::panel_open(world);
                    let mut state = world.resource_mut::<MenuState>();
                    let open = state.menu.is_open();
                    let action = match m.get_one::<String>("action").map(String::as_str) {
                        Some("open") => Action::Open,
                        Some("close") => Action::Close,
                        Some("up") => Action::Up,
                        Some("down") => Action::Down,
                        Some("left") => Action::Left,
                        Some("right") => Action::Right,
                        Some("tab-next") => Action::TabNext,
                        Some("tab-prev") => Action::TabPrev,
                        Some("select") => Action::Confirm,
                        Some("back") => Action::Back,
                        Some("workshop-page") => Action::RiderPage,
                        // The browser page's tap on a text field's row, sent
                        // when the focus its keyboard needs took the app's
                        // own tap (spec 3.2.1 *Text fields*).
                        Some("tap") => Action::Click(
                            m.get_one::<usize>("n").copied().unwrap_or(1).max(1) - 1,
                        ),
                        // A ride's page of the training history.
                        Some("ride") => Action::OpenSub(sub::Page::HistoryRide(
                            m.get_one::<usize>("n").copied().unwrap_or(1).max(1) - 1,
                        )),
                        // The question about Strava's waiting recordings.
                        Some("strava-waiting") => Action::OpenSub(sub::Page::StravaWaiting),
                        // The Strava page (Navi → Strava; spec 2.8.1).
                        Some("strava") => Action::OpenSub(sub::Page::Strava),
                        // Navi → Riders in this ride (scenes: the Echo
                        // rider's row, spec 7 *Echo bot*).
                        Some("riders") => Action::OpenSub(sub::Page::RiderList),
                        // The workshop's Rider tab → Name, height, weight:
                        // Back leads to the workshop again (spec 14 Phase 4,
                        // 4T).
                        Some("own-rider") if over => Action::OverWorkshop(sub::Page::OwnRider),
                        Some("own-rider") => Action::OpenSub(sub::Page::OwnRider),
                        // Settings → Controls → … → Bots (the bots' power
                        // range; scenes, tests).
                        Some("bots") => Action::OpenSub(sub::Page::Bots),
                        // Settings → Voice (spec 7.1.7 Q16; scenes, tests).
                        Some("voice") => Action::OpenSub(sub::Page::Voice),
                        // World → Time → Season (spec 14 Phase 9 Q13; scenes).
                        Some("season") => Action::OpenSub(sub::Page::Season),
                        // Devices → the sensor bridge (spec 14 Phase 10,
                        // 10D.2; scenes, the bridge test).
                        Some("bridge") => Action::OpenSub(sub::Page::Bridge),
                        // Devices → ANT+ (spec 14 Phase 17; scenes).
                        Some("ant") => Action::OpenSub(sub::Page::Ant),
                        // Settings → Devices and its role pages (decision
                        // of 2026-12-11; scenes, tests).
                        Some("devices") => Action::OpenSub(sub::Page::Devices),
                        Some("trainer") => Action::OpenSub(sub::Page::Trainer),
                        Some("steering") => Action::OpenSub(sub::Page::Steering),
                        // Devices → Search for devices: the list (scenes,
                        // the ANT+ pictures).
                        Some("device-search") => Action::OpenSub(sub::Page::DeviceSearch),
                        // One device's page (scenes, the ANT+ pictures).
                        Some("device") => Action::OpenSub(sub::Page::Device(
                            m.get_one::<usize>("n").copied().unwrap_or(1).max(1) - 1,
                        )),
                        // World → Traffic (spec 14 Phase 18, 3.4.2 Q1; scenes).
                        Some("traffic") => Action::OpenSub(sub::Page::Traffic),
                        // World → Regions and its download list (spec 4.7.4
                        // R-2; scenes).
                        Some("regions") => Action::OpenSub(sub::Page::Regions),
                        Some("region-downloads") => Action::OpenSub(sub::Page::RegionDownloads),
                        // World → Change world: the server's streamed worlds
                        // (spec 3.2.1; scenes, tests).
                        Some("worlds") => Action::OpenSub(sub::Page::Worlds),
                        // Where to ride's places and About this place
                        // (spec 4.7.5 E6; scenes, tests).
                        Some("places-featured") => Action::OpenSub(sub::Page::PlacesFeatured),
                        Some("places-recent") => Action::OpenSub(sub::Page::PlacesRecent),
                        Some("places-near") => Action::OpenSub(sub::Page::PlacesNear),
                        Some("place-info") => Action::OpenSub(sub::Page::PlaceInfo),
                        // Where to ride → Download for offline (spec 4.7.5
                        // O1; scenes, tests).
                        Some("offline-area") => Action::OpenSub(sub::Page::OfflineArea),
                        // Settings → Display → Camera (spec 3.2.6 C4; scenes).
                        Some("camera") => Action::OpenSub(sub::Page::Camera),
                        // … → HUD → Navi screens (spec 3.2 H3; scenes).
                        Some("navi") => Action::OpenSub(sub::Page::NaviScreens),
                        // Settings → Devices → Heart rate, its Discover list
                        // and a found sensor (spec 3.4.2; scenes, tests).
                        Some("hr") => Action::OpenSub(sub::Page::HeartRate),
                        Some("hr-scan") => Action::OpenSub(sub::Page::HeartRateScan),
                        Some("hr-sensor") => Action::OpenSub(sub::Page::HeartRateSensor(
                            hr_at.ok_or_else(|| format!("no heart-rate sensor {}", hr_n + 1))?,
                        )),
                        // The echo test page (spec 7.1.14; Shift+E, scenes).
                        Some("echo-test") => Action::OpenSub(sub::Page::EchoTest),
                        // Settings → Account → Folders (desktop; spec 3.2.4a).
                        Some("folders") => Action::OpenSub(sub::Page::Folders),
                        // Navi → GPX import (spec 2.7; scenes).
                        Some("gpx-import") => Action::OpenSub(sub::Page::GpxImport),
                        // Ride → Host a ride: the route page, the GPX
                        // preview and the join link (spec 2.7; scenes).
                        Some("host-route") => Action::OpenSub(sub::Page::HostRoute),
                        Some("host-gpx") => Action::OpenSub(sub::Page::HostGpx),
                        Some("host-link") => Action::OpenSub(sub::Page::HostLink),
                        // Navi → Routes (Save this route, spec 2.7 G5).
                        Some("routes") => Action::OpenSub(sub::Page::Routes),
                        // An imported GPX's preview (spec 2.7; scenes).
                        Some("gpx-preview") => Action::OpenSub(sub::Page::GpxPreview),
                        _ if open => Action::Close,
                        _ => Action::Open,
                    };
                    state.queued.push(action);
                    Ok(String::new())
                },
            ));
    }
}

/// The menu model and its input state.
#[derive(Resource, Default)]
pub struct MenuState {
    pub menu: Menu,
    repeat: NavRepeat,
    /// Actions from the console command `menu`, applied next frame.
    queued: Vec<Action>,
    /// When the menu opened over the workshop ([`Menu::over_workshop`]).
    over_since: Option<f64>,
}

impl MenuState {
    /// Applies `action` next frame, as if it came from the input (the
    /// steering is held and released as the menu opens and closes).
    pub fn queue(&mut self, action: Action) {
        self.queued.push(action);
    }

    /// The queued actions, taken out (for tests without the menu's input).
    #[cfg(test)]
    pub(crate) fn take_queued(&mut self) -> Vec<Action> {
        std::mem::take(&mut self.queued)
    }
}

/// The settings to show (the defaults without the settings plugin).
fn settings(world: &World) -> &Settings {
    static DEFAULT: std::sync::OnceLock<Settings> = std::sync::OnceLock::new();
    world
        .get_resource::<UserSettings>()
        .map_or_else(|| DEFAULT.get_or_init(Settings::default), |s| &s.settings)
}

/// The browser's workshop app (spec 14 Phase 4, 4Q): the menu's own top
/// and Settings pages ([`ocw_client::menu::model::WORKSHOP_TOP_ITEMS`]),
/// and the rider profiles' pages, which the browser app leaves out.
#[derive(Resource, Debug, Clone, Copy, Default)]
pub struct WorkshopAppMenu;

fn workshop_app(world: &World) -> bool {
    world.contains_resource::<WorkshopAppMenu>()
}

pub(crate) fn platform(world: &World) -> Platform {
    world
        .get_resource::<UiPlatform>()
        .map_or(Platform::Desktop, |p| p.0)
}

/// The setting a row changes (`set KEY …` on ← / → / Confirm).
pub fn row_setting(row: &Row) -> Option<&str> {
    let line = row
        .left
        .as_deref()
        .or(row.right.as_deref())
        .or(match &row.confirm {
            Some(sub::Activate::Command(l)) => Some(l.as_str()),
            _ => None,
        })?;
    let rest = line.strip_prefix("set ")?;
    rest.split_whitespace().next()
}

/// Leaves out the rows of settings and pages this platform does not have.
pub fn for_platform(rows: Vec<Row>, platform: Platform) -> Vec<Row> {
    rows.into_iter()
        .filter(|r| row_setting(r).is_none_or(|k| applies(k, platform)))
        .filter(|r| !matches!(r.confirm, Some(sub::Activate::Open(p)) if !p.on(platform)))
        .collect()
}

/// [`for_platform`] for the app: the workshop app keeps the rider
/// profiles' pages (its `riders.*` commands, 4Q).
fn for_app(world: &World, rows: Vec<Row>) -> Vec<Row> {
    let platform = platform(world);
    if !workshop_app(world) {
        return for_platform(rows, platform);
    }
    rows.into_iter()
        .filter(|r| row_setting(r).is_none_or(|k| applies(k, platform)))
        .filter(|r| {
            !matches!(r.confirm, Some(sub::Activate::Open(p))
                if !p.on(platform) && !matches!(p, sub::Page::Riders | sub::Page::Rider(_)))
        })
        .collect()
}

/// The rows of a sub page: the shared pages from the shared resources,
/// the app's own from its hooks.
pub fn sub_rows(world: &World, page: sub::Page) -> Vec<Row> {
    let s = settings(world);
    let hooks = world
        .get_resource::<MenuHooks>()
        .copied()
        .unwrap_or_default();
    let rows = if let Some(rows) = crate::where_to_ride::rows(world, page) {
        // The start room's Where to ride (spec 3.2.8 stage 6).
        rows
    } else if matches!(page, sub::Page::OpenRooms | sub::Page::OpenRoom(_)) {
        crate::open_rooms::rows(world, page)
    } else if ocw_client::menu::planned::is_page(page) {
        // Planned rides (stage 7).
        crate::planned::rows(world, page)
    } else if page.is_history_page() {
        ocw_client::menu::history::rows(page, &crate::history::info(world))
    } else if page.is_binding_page() {
        sub::binding_rows(page, s, platform(world) == Platform::Desktop)
    } else if page == sub::Page::RiderList {
        world
            .get_resource::<RiderList>()
            .map(|l| l.menu_rows())
            .unwrap_or_default()
    } else if page == sub::Page::OwnRider {
        let r = crate::rider_commands::own_rider(world);
        let none = Riders::default();
        let riders = world.get_resource::<crate::profiles::RiderProfiles>();
        sub::own_rider_rows(&r, riders.map_or(&none, |p| &p.riders))
    } else if page == sub::Page::Account {
        let empty = AccountMenu::default();
        let info = world.get_resource::<AccountMenu>().unwrap_or(&empty);
        let mut rows = ocw_client::account::rows(info, platform(world) == Platform::Desktop);
        // The world keys this rider trusts (spec §4.7 *User keys*).
        let n = world
            .get_resource::<crate::trust::TrustedKeys>()
            .map_or(0, |k| k.keys.keys.len());
        rows.push(sub::open_row(
            "Trusted world keys",
            Some(n.to_string()),
            sub::Page::TrustedKeys,
        ));
        rows
    } else if matches!(page, sub::Page::TrustedKeys | sub::Page::TrustedKey(_)) {
        let empty = crate::trust::TrustedKeys::default();
        let k = world
            .get_resource::<crate::trust::TrustedKeys>()
            .unwrap_or(&empty);
        ocw_client::menu::trust::rows(page, &k.keys.keys, k.warning.as_deref())
    } else if page.is_place_page() {
        // Where to ride's places (spec 4.7.5 E6), the same in both apps.
        crate::places::rows(world, page)
    } else if page == sub::Page::HostGpx {
        // Host a ride → Import GPX (spec 2.7): the import's state.
        crate::gpx_host::rows(world)
    } else if page == sub::Page::Join {
        world
            .get_resource::<crate::join::JoinUi>()
            .map(|u| ocw_client::menu::join::rows(page, &u.info))
            .unwrap_or_default()
    } else if page == sub::Page::GpxPreview {
        // An imported GPX before it is ridden (spec 2.7 stages 2 and 3).
        world
            .get_resource::<crate::gpx_preview::GpxPreviewMenu>()
            .map(|m| ocw_client::menu::gpx_preview::rows(&m.state))
            .unwrap_or_default()
    } else if page == sub::Page::ViewDistance {
        // The preset's distance and what runs (spec §14 Phase 10, 10G).
        ocw_client::view_distance::rows(s, &crate::view_distance::info(world))
    } else if page == sub::Page::TimeMachine {
        let info = world
            .get_resource::<TimeMachine>()
            .map(|t| t.0.clone())
            .unwrap_or_default();
        ocw_client::menu::time::rows(&info, calendar_info(world))
    } else if let sub::Page::Calendar(c) = page {
        ocw_client::menu::calendar::rows(&c, calendar_info(world))
    } else if let sub::Page::CalendarDates(c) = page {
        ocw_client::menu::calendar::dates_rows(&c, calendar_info(world))
    } else if page == sub::Page::Season {
        ocw_client::menu::calendar::season_rows(calendar_info(world))
    } else if page.is_weather_page() {
        let w = world
            .get_resource::<WeatherMenu>()
            .map(|w| w.0.clone())
            .unwrap_or_default();
        ocw_client::menu::weather::rows(page, &w)
    } else if ocw_client::menu::regions::is_regions_page(page) {
        // World → Regions (spec 4.7.4 R-2): the index, the selection and
        // the app's downloads.
        crate::regions::rows(world, page)
    } else if ocw_client::menu::traffic::is_traffic_page(page) {
        // World → Traffic (spec 14 Phase 18): the session's road
        // traffic and who decides it.
        let info = crate::traffic::menu_info(world, platform(world));
        ocw_client::menu::traffic::rows(page, s, &info)
    } else if page == sub::Page::EchoTest {
        // The echo test page (spec 7.1.14): its mode and the server test.
        let empty = VoiceMenuInfo::default();
        let info = world.get_resource::<VoiceMenu>().map_or(&empty, |v| &v.0);
        let state = world
            .get_resource::<crate::echo_test::EchoTestState>()
            .map(|e| e.page.clone())
            .unwrap_or_default();
        ocw_client::menu::voice::echo_test_rows(s, info, &state)
    } else if page.is_voice_page() {
        let empty = VoiceMenuInfo::default();
        let info = world.get_resource::<VoiceMenu>().map_or(&empty, |v| &v.0);
        ocw_client::menu::voice::rows(page, s, info)
    } else if page.is_devices_page() {
        // Devices → Trainer and Steering add their settings rows
        // (difficulty, virtual trainer, wheel; sensitivity, dead zone,
        // invert).
        ocw_client::menu::devices::page_rows(page, &devices_info(world), s)
    } else if page == sub::Page::Audio {
        let empty = AudioDevices::default();
        let devices = world
            .get_resource::<AudioDeviceMenu>()
            .map_or(&empty, |d| &d.0);
        sub::audio_rows(s, devices)
    } else if let Some(rows) = (hooks.rows)(world, page) {
        rows
    } else {
        let default = Riders::default();
        let riders = (hooks.riders)(world).unwrap_or(&default);
        let mut rows = sub::rows(page, s, riders);
        // The log in the headset (spec 14I), where the app has it (the
        // browser's WebXR build, the desktop while VR runs).
        if page == sub::Page::Vr
            && let Some(log) = world.get_resource::<crate::vr_log::VrLog>()
        {
            let mut r = Row::action("VR log", "vr.log toggle");
            r.value = Some(if log.open { "on" } else { "off" }.into());
            rows.push(r);
        }
        // Graphics says when the shadows are off and why (spec 14 Phase
        // 10, 10G: off by default on iOS WebKit with WebGL 2).
        if page == sub::Page::Graphics
            && let Some(row) = shadows_row(world)
        {
            let at = rows
                .iter()
                .position(|r| row_setting(r) == Some("display.quality"))
                .map_or(0, |i| i + 1);
            rows.insert(at, row);
        }
        // The own ride photos off on this platform (10G: off by default
        // on iOS WebKit with WebGL 2): Graphics → Ride photographer and
        // its My photographer row say so.
        if let Some(off) = world
            .get_resource::<crate::photographer::PhotosOff>()
            .copied()
        {
            photos_off_rows(&mut rows, page, off);
        }
        rows
    };
    let mut rows = rows;
    // World → Traffic (spec 3.4.2 Q1): the row of both apps' World page
    // shows the master switch.
    if page == sub::Page::WorldHome
        && let Some(r) = rows
            .iter_mut()
            .find(|r| r.confirm == Some(sub::Activate::Open(sub::Page::Traffic)))
    {
        r.value = Some(
            s.get("traffic.enabled")
                .map_or_else(|_| "-".into(), |v| v.to_string()),
        );
    }
    for_app(world, rows)
}

/// The photographer's rows while the own photos are off (`off`): the
/// value says so and why, whatever the setting.
fn photos_off_rows(rows: &mut [Row], page: sub::Page, off: crate::photographer::PhotosOff) {
    for r in rows.iter_mut() {
        let graphics = page == sub::Page::Graphics
            && r.confirm == Some(sub::Activate::Open(sub::Page::Photographer));
        let own = page == sub::Page::Photographer && row_setting(r) == Some("photographer.enabled");
        if graphics {
            let hidden = r
                .value
                .as_deref()
                .is_some_and(|v| v.ends_with("others hidden"));
            r.value = Some(if hidden {
                format!("{}, others hidden", off.short())
            } else {
                off.short().into()
            });
        } else if own {
            r.value = Some(off.short().into());
        }
    }
}

/// Graphics' Shadows row while the shadows are off (`None`: they are on,
/// the row is not shown).
fn shadows_row(world: &World) -> Option<Row> {
    let s = world.get_resource::<ocw_render::switches::RenderSwitches>()?;
    s.no_shadow.then(|| Row {
        label: "Shadows".into(),
        value: Some(s.shadows_off_why.short().into()),
        left: None,
        right: None,
        confirm: None,
    })
}

/// The calendar's knowledge of the clock and the place (empty without the
/// time machine's plugin).
fn calendar_info(world: &World) -> &ocw_client::menu::calendar::CalendarInfo {
    static EMPTY: std::sync::OnceLock<ocw_client::menu::calendar::CalendarInfo> =
        std::sync::OnceLock::new();
    world
        .get_resource::<crate::calendar::CalendarMenu>()
        .map_or_else(|| EMPTY.get_or_init(Default::default), |c| &c.0)
}

/// Text of a page beyond its fixed description.
fn page_text(world: &World, page: Page) -> Vec<String> {
    // To the start room and back (spec 3.2.8).
    if let Some(t) = crate::room::page_text(world, page) {
        return t;
    }
    if page == Page::Sub(sub::Page::OwnRider) {
        return crate::rider_commands::own_note(world).into_iter().collect();
    }
    // The import's progress, error or report (spec 2.7).
    if page == Page::Sub(sub::Page::GpxPreview) {
        return world
            .get_resource::<crate::gpx_preview::GpxPreviewMenu>()
            .map(|m| ocw_client::menu::gpx_preview::text(&m.state))
            .unwrap_or_default();
    }
    if page == Page::Sub(sub::Page::Join) {
        return world
            .get_resource::<crate::join::JoinUi>()
            .map(|u| ocw_client::menu::join::text(&u.info, crate::now(world)))
            .unwrap_or_default();
    }
    // Where the seasons are weak, the Season page says so (spec §14 Phase
    // 9 Q13).
    if page == Page::Sub(sub::Page::Season) {
        return ocw_client::menu::calendar::season_note(calendar_info(world))
            .into_iter()
            .collect();
    }
    // Why the shadows are off (spec 14 Phase 10, 10G).
    if page == Page::Sub(sub::Page::Graphics)
        && let Some(s) = world.get_resource::<ocw_render::switches::RenderSwitches>()
        && s.no_shadow
    {
        let mut out = vec![format!("Shadows off: {}.", s.shadows_off_why.long())];
        out.extend(
            world
                .get_resource::<MenuHooks>()
                .map_or_else(Vec::new, |h| (h.text)(world, page)),
        );
        return out;
    }
    // Why the own ride photos are off (10G).
    if page == Page::Sub(sub::Page::Photographer)
        && let Some(off) = world.get_resource::<crate::photographer::PhotosOff>()
    {
        let mut out = vec![format!(
            "Ride photos off: {}. photos=1 in the address turns them on.",
            off.long()
        )];
        out.extend(
            world
                .get_resource::<MenuHooks>()
                .map_or_else(Vec::new, |h| (h.text)(world, page)),
        );
        return out;
    }
    world
        .get_resource::<MenuHooks>()
        .map_or_else(Vec::new, |h| (h.text)(world, page))
}

pub(crate) fn menu_input(world: &mut World) {
    let platform = platform(world);
    {
        let mut state = world.resource_mut::<MenuState>();
        if state.menu.platform() != platform && !state.menu.is_open() {
            state.menu = Menu::for_platform(platform);
        }
    }
    let workshop = workshop_app(world);
    if world.resource::<MenuState>().menu.workshop_app() != workshop {
        world
            .resource_mut::<MenuState>()
            .menu
            .set_workshop_app(workshop);
    }
    let mode = world
        .get_resource::<MenuRideMode>()
        .map(|m| m.0)
        .unwrap_or_default();
    world.resource_mut::<MenuState>().menu.set_ride_mode(mode);
    crate::room::follow_load(world);
    crate::where_to_ride::prepare(world);
    crate::planned::prepare(world);
    crate::ride_line::prepare(world);
    // Touch mode in a short window (spec 3.2.2): lists paged by the room
    // the renderer measured for finger-sized rows.
    let room = world
        .get_resource::<ocw_render::menu::MenuFit>()
        .and_then(|f| f.room);
    world.resource_mut::<MenuState>().menu.set_room(room);
    // A field that just started gets the on-screen arrows for a
    // touch without the phone keyboard (spec 3.2.1 *Text fields*).
    crate::text_entry::observe(world);
    // A text field of Ride → Join is typed into: this frame's keys are its.
    // A tap elsewhere leaves it: the menu takes the tap (`false`).
    // The ANT+ network key is typed (Devices → ANT+, spec 14 Phase 17).
    // The account page's sign-in code is typed (spec 9.2).
    if crate::join::capture(world)
        | crate::key_entry::capture(world)
        | crate::code_entry::capture(world)
        | crate::gpx_preview::capture(world)
        | crate::places::capture(world)
    {
        world.resource_mut::<MenuState>().repeat.reset();
        world.resource_mut::<MenuPointer>().0.clear();
        return;
    }
    // A binding row waits for its new key or button (spec §3.2.1 M9):
    // this frame's input is that, not the menu's.
    if crate::bindings::capture(world) {
        world.resource_mut::<MenuState>().repeat.reset();
        world.resource_mut::<MenuPointer>().0.clear();
        return;
    }
    // World → Regions: the globe beside the page has the keys and the pad
    // (Tab / Y), spec 4.7.4 R-3.
    if crate::regions::capture(world) {
        world.resource_mut::<MenuState>().repeat.reset();
        return;
    }
    let swap = settings(world)
        .get("controls.pad_confirm")
        .is_ok_and(|v| v.to_string() == "east");
    let mut pressed = {
        let keys = world.get_resource::<ButtonInput<KeyCode>>().cloned();
        let mut q = world.query::<&Gamepad>();
        controls::pressed(keys.as_ref(), q.iter(world), swap)
    };
    // A text field just ended with Enter / Esc / Tab: that key, seen held
    // a frame late (`key.tap`, the page's text bar), must not act again
    // (taps still count).
    if crate::text_entry::take_swallow(world) {
        pressed = Default::default();
    }
    // An Enter, A or tap meant to skip the camera flight does not start the
    // list's first row (spec 3.2.8).
    let quiet = world.resource::<MenuState>().menu.page() == Some(Page::Room)
        && crate::room::list_just_opened(world)
        || crate::planned::question_just_came(world)
        || crate::ride_line::question_just_came(world);
    // Nor does one on *Try again* start the *Join* that came in its place.
    let no_join = {
        let page = world.resource::<MenuState>().menu.page();
        matches!(page, Some(Page::Sub(sub::Page::OpenRoom(_))))
            && crate::rooms::join_just_came(world)
            || crate::where_to_ride::ride_just_came(world)
            || crate::planned::join_just_came(world)
    };
    if quiet || (no_join && world.resource::<MenuState>().menu.focus() == 0) {
        pressed.confirm = false;
    }
    let console_open = world.resource::<ConsoleState>().is_open();
    let open = world.resource::<MenuState>().menu.is_open();
    // The app's own use of Esc, if any; else it opens the menu, in unicorn
    // mode too (nothing to free there: the pointer is never caught).
    if pressed.escape && !open && !console_open {
        let escape = world
            .get_resource::<MenuHooks>()
            .map(|h| h.escape)
            .unwrap_or(|_| false);
        if escape(world) {
            pressed.escape = false;
        }
    }
    let now = crate::now(world);
    let dt = world
        .get_resource::<Time>()
        .map_or(0.0, |t| t.delta_secs_f64());
    let context = *world.resource::<InputContext>();
    let moved = world
        .get_resource::<AccumulatedMouseMotion>()
        .is_some_and(|m| m.delta != Vec2::ZERO);
    let mut pointer_events = std::mem::take(&mut world.resource_mut::<MenuPointer>().0);
    // Twice quickly on the workshop's row is one press: the second one does
    // not land on the page that came in its place (spec 14 Phase 4, 4T).
    if (world.resource::<MenuState>().over_since)
        .is_some_and(|t| now - t < crate::workshop::DOUBLE_PRESS_S)
    {
        pressed.confirm = false;
        pointer_events.retain(|e| matches!(e, MenuPointerEvent::Hover(_)));
    }
    let calendar_open = matches!(
        world.resource::<MenuState>().menu.page(),
        Some(Page::Sub(sub::Page::Calendar(_)))
    );
    let mut actions = std::mem::take(&mut world.resource_mut::<MenuState>().queued);
    let mut beside = None;
    let mut spot = None;
    let results =
        !open && !console_open && crate::client(world).is_some_and(|c| c.results_showing(now));
    if results && (pressed.escape || pressed.confirm || pressed.back) {
        // An event's results panel is up: Esc / Enter / B close it first
        // (spec §2.3), the menu opens on the next press.
        if let Some(mut c) = crate::client_mut(world) {
            c.dismiss_results(now);
        }
        world.resource_mut::<MenuState>().repeat.reset();
    } else if console_open {
        // The console has the keys; Esc closes it first (never the app).
        if pressed.escape {
            world.resource_mut::<ConsoleState>().set_open(false);
        }
        world.resource_mut::<MenuState>().repeat.reset();
    } else if (!open && context != InputContext::Workshop) || context == InputContext::Menu {
        // Navigation starts once the frame began in the menu's context:
        // the key that opened the menu does not also move its focus.
        let step = if open {
            world
                .resource_mut::<MenuState>()
                .repeat
                .update(pressed.held, pressed.tapped, dt)
                + pressed.step
        } else {
            0
        };
        actions.extend(controls::actions(&pressed, step, open));
        // Hover only when the mouse moved: rows appearing under a resting
        // pointer (a new page) must not take the focus.
        actions.extend(pointer_events.into_iter().filter_map(|e| match e {
            MenuPointerEvent::Hover(i) => moved.then_some(Action::Hover(i)),
            // The VR laser pointer's dot moved onto it (spec 14I, stage 2).
            MenuPointerEvent::Aim(i) => Some(Action::Hover(i)),
            MenuPointerEvent::Click(i) => {
                (!(quiet || no_join && i == 0)).then_some(Action::Click(i))
            }
            MenuPointerEvent::Beside(i) => {
                beside = (!quiet).then_some(i);
                None
            }
            MenuPointerEvent::Spot(i) => {
                spot = Some(i);
                None
            }
            MenuPointerEvent::Step(i, dir) => Some(Action::Step(i, dir)),
            MenuPointerEvent::Back => Some(Action::Back),
            // A swipe over the calendar: the next / previous month.
            MenuPointerEvent::Swipe(dir) => calendar_open.then_some(if dir > 0 {
                Action::TabNext
            } else {
                Action::TabPrev
            }),
        }));
    }
    // A row of the list beside a card: back to the list, and that row.
    if let Some(i) = beside {
        actions.extend([Action::Back, Action::Click(i)]);
    }
    // A day of the calendar beside the page.
    if let Some(i) = spot {
        actions.extend(crate::planned::press(world, i));
    }
    // The open card of a planned ride joins by itself (spec 3.2.8 stage 8).
    if crate::planned::joins_itself(world, &actions) {
        actions.push(Action::Click(0));
    }
    let mut lines = Vec::new();
    world.resource_scope(|world, mut state: Mut<MenuState>| {
        let rows = |p| sub_rows(world, p);
        for action in actions {
            if let Effect::Command(line) = state.menu.apply_with(action, rows) {
                lines.push(line);
            }
        }
        // The browser's Workshop item opens the locked page (Phase 10 Q5);
        // signed in, the account's workshop opens instead (4O part 3).
        if state.menu.page() == Some(Page::WorkshopLocked) {
            let h = crate::workshop::host(world);
            if h.requires_account && (h.signed_in)(world) {
                state.menu.apply(Action::Close);
                lines.push("workshop open".into());
            }
        }
    });
    lines.retain(|l| !crate::planned::pressed_wait(world, l));
    {
        let mut console = world.resource_mut::<ConsoleState>();
        for line in lines {
            console.queue(line);
        }
    }
    {
        let mut s = world.resource_mut::<MenuState>();
        s.over_since = (s.menu.over_workshop()).then(|| s.over_since.unwrap_or(now));
    }
    let now_open = world.resource::<MenuState>().menu.is_open();
    if now_open != open {
        if !now_open {
            world.resource_mut::<MenuState>().repeat.reset();
        }
        info!("menu {}", if now_open { "opened" } else { "closed" });
        // (The workshop still there under it has the steering held.)
        let held = !now_open && crate::workshop::panel_open(world);
        if !held && let Some(mut c) = crate::client_mut(world) {
            if now_open {
                c.hold_steering();
            } else {
                c.release_steering();
            }
        }
    }
}

/// The view of the menu as it is now.
pub fn view_of(world: &World, menu: &Menu) -> MenuView {
    let Some(page) = menu.page() else {
        return MenuView::default();
    };
    let weather = world.get_resource::<WeatherMenu>();
    let rider_list = world.get_resource::<RiderList>();
    let history = match page {
        Page::Sub(p) if p.is_history_page() => Some(crate::history::info(world)),
        Page::ConfirmDelete => Some(crate::history::info(world)),
        _ => None,
    };
    // The ride a delete asks about (spec 14 Phase 7, 7A).
    let deleting = (page == Page::ConfirmDelete)
        .then(|| {
            menu.pending()
                .and_then(ocw_client::menu::history::delete_index)
        })
        .flatten();
    let history_text = match (page, &history) {
        (Page::Sub(p), Some(h)) => ocw_client::menu::history::text(p, h),
        (Page::ConfirmDelete, Some(h)) => deleting
            .map(|k| ocw_client::menu::history::delete_text(k, h))
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    let (trust_status, trust_text, emphasis) = trust_view(world, menu, page);
    let mut view = MenuView {
        open: true,
        // The trust dialog's warning, world and data sources all fit.
        // The GPX preview of Host a ride and of the browser's import
        // (spec 2.7, one model): its map, report and rows fit a wide panel.
        wide: matches!(
            page,
            Page::ConfirmTrust
                | Page::ConfirmPatch
                | Page::Sub(sub::Page::HostGpx | sub::Page::GpxPreview)
        ),
        title: menu.title().into(),
        emphasis,
        // The top page has no status line (user, 2026-11-29): the HUD
        // shows power, speed, trainer and autodrive.
        status: match (page, world.get_resource::<RideView>(), weather) {
            _ if !trust_status.is_empty() => trust_status,
            // The start room's list says who rides (spec 3.2.8).
            (Page::Room, _, _) => menu
                .room_list()
                .map(|l| l.rider.clone())
                .unwrap_or_default(),
            // The weather now and who sets it (spec §14 Phase 9, S5).
            (Page::Sub(p), _, Some(w)) if p.is_weather_page() => {
                ocw_client::menu::weather::status(p, w, menu.focus())
            }
            (Page::Sub(sub::Page::RiderList), _, _) => {
                rider_list.map(|l| l.summary()).unwrap_or_default()
            }
            // World → Regions: what downloads (spec 4.7.4 R-2).
            // (The Regions page itself has none: its action and Downloads
            // rows say it, the page is full.) Without the globe (a phone
            // in portrait) its bar's attribution moves here.
            (Page::Sub(p), _, _) if ocw_client::menu::regions::is_regions_page(p) => {
                let s = if p == sub::Page::Regions {
                    String::new()
                } else {
                    crate::regions::status(world)
                };
                if crate::regions::with_globe(p) && !crate::regions::globe_shown(world) {
                    crate::regions::with_attribution(s)
                } else {
                    s
                }
            }
            (Page::Sub(sub::Page::Account), _, _) => world
                .get_resource::<AccountMenu>()
                .map(|a| a.status())
                .unwrap_or_default(),
            (Page::ConfirmDelete, _, _) => match (deleting, &history) {
                (Some(k), Some(h)) => {
                    ocw_client::menu::history::status(sub::Page::HistoryRide(k), h)
                }
                _ => String::new(),
            },
            (Page::Sub(p), _, _) if history.is_some() => {
                ocw_client::menu::history::status(p, history.as_ref().expect("some"))
            }
            (Page::Sub(p), _, _) if p.is_devices_page() => {
                ocw_client::menu::devices::status(p, &devices_info(world))
            }
            (Page::Sub(sub::Page::BindGroup(g)), _, _) => crate::bindings::status(world, Some(g)),
            // Who sets the time; the calendar's focused day (spec §14
            // Phase 9 S9).
            (Page::Sub(sub::Page::TimeMachine), _, _) => world
                .get_resource::<TimeMachine>()
                .map(|t| ocw_client::menu::time::status(t))
                .unwrap_or_default(),
            (Page::Sub(sub::Page::Calendar(c)), _, _) => {
                ocw_client::menu::calendar::status(&c, calendar_info(world), menu.focus())
            }
            (Page::Sub(sub::Page::Bindings), _, _) => crate::bindings::status(world, None),
            // The focused tile's name under pictures without names (4N).
            (Page::Sub(sub::Page::CharacterPick(a)), _, _) => {
                let hooks = world
                    .get_resource::<MenuHooks>()
                    .copied()
                    .unwrap_or_default();
                let rider = (hooks.riders)(world)
                    .map_or_else(ocw_client::riders::Rider::default, Riders::active);
                ocw_client::menu::character::status(a, &rider, menu.focus())
            }
            _ => String::new(),
        },
        text: menu
            .text()
            .iter()
            .map(|&s| s.to_owned())
            .chain(page_text(world, page))
            // The generic note, the device flow's code and URL, the last
            // sign-in message.
            .chain(match page {
                // World → Regions: the selection, sizes, disk (4.7.4 R-2).
                Page::Sub(p) if ocw_client::menu::regions::is_regions_page(p) => {
                    crate::regions::text(world, p)
                }
                // The region's delete / cancel question.
                Page::ConfirmRegionDelete | Page::ConfirmRegionCancel => menu
                    .pending()
                    .map(|l| crate::regions::confirm_text(world, l))
                    .unwrap_or_default(),
                // Host a ride → Import GPX: the report (spec 2.7).
                Page::Sub(sub::Page::HostGpx) => crate::gpx_host::text(world),
                Page::Sub(sub::Page::Account) => {
                    let empty = AccountMenu::default();
                    let a = world.get_resource::<AccountMenu>().unwrap_or(&empty);
                    // The note asks to sign in: only while signed out.
                    (!a.signed_in())
                        .then(|| a.note())
                        .into_iter()
                        .chain(a.text())
                        .collect()
                }
                _ => Vec::new(),
            })
            .chain(history_text)
            .chain(trust_text)
            .collect(),
        items: menu
            .labels()
            .into_iter()
            .map(|l| {
                if l == ocw_client::menu::model::RACE_LABEL {
                    ocw_client::menu::model::race_label(crate::settings::units(world))
                } else {
                    l
                }
            })
            .collect(),
        focused: menu.focus(),
        hint: crate::regions::globe_hint(world)
            .filter(|_| matches!(page, Page::Sub(p) if crate::regions::with_globe(p)))
            .unwrap_or_else(|| ocw_client::menu::hint(page, menu.list_pages(), menu.depth())),
        dimmed: menu.dimmed(),
        grid: match page {
            Page::Sub(p @ sub::Page::WeatherPresets) if p.grid_columns().is_some() => {
                let clear = WeatherMenu::default();
                Some(ocw_client::menu::weather::grid(weather.unwrap_or(&clear)))
            }
            // The character editor's tiles (spec §14 Phase 4, 4N).
            Page::Sub(sub::Page::CharacterPick(a)) => {
                let hooks = world
                    .get_resource::<MenuHooks>()
                    .copied()
                    .unwrap_or_default();
                let rider = (hooks.riders)(world)
                    .map_or_else(ocw_client::riders::Rider::default, Riders::active);
                // The pictures show the rider's own kit colours and the
                // kit it wears (spec §14 Phase 4, 4N).
                let local = world
                    .get_resource::<RideView>()
                    .and_then(|v| v.riders.iter().find(|r| r.is_local));
                let look = local.and_then(|r| r.look).unwrap_or_default();
                let kit = local
                    .map(|r| ocw_render::riders::kit_variants(&r.parts))
                    .unwrap_or_default();
                Some(ocw_client::menu::character::grid_for(
                    a, &rider, &look, &kit,
                ))
            }
            _ => None,
        },
        // The character editor: the panel at the side, the rider beside it.
        side: matches!(page, Page::Sub(p) if ocw_client::menu::character::is_editor_page(p)),
        // The rider list's unicorns and damage dots (13E, 12F); the
        // warning dot on a binding in conflict (M9).
        marks: match (page, rider_list) {
            (Page::Sub(sub::Page::RiderList), Some(l)) => menu
                .shown_rows()
                .into_iter()
                .map(|r| r.and_then(|i| l.mark(i)).unwrap_or_default())
                .collect(),
            (Page::Sub(sub::Page::BindGroup(g)), _) => {
                let actions = crate::bindings::group_actions(world, g);
                let warn = ocw_sim::damage::Status::Warning;
                menu.shown_rows()
                    .into_iter()
                    .map(|r| ocw_render::menu::RowMark {
                        unicorn: false,
                        echo: false,
                        dot: r
                            .and_then(|i| actions.get(i))
                            .filter(|a| crate::bindings::in_conflict(world, **a))
                            .map(|_| (warn.icon().to_owned(), warn.rgb())),
                        cursor: None,
                    })
                    .collect()
            }
            _ => Vec::new(),
        },
        // The power curve (spec §14 Phase 7).
        chart: match (page, &history) {
            (Page::Sub(p), Some(h)) => ocw_client::menu::history::chart(p, h),
            _ => None,
        },
        // The ride's track beside it (spec 14 Phase 7, 7A).
        map: match (page, &history) {
            // The GPX preview of Host a ride (spec 2.7): the route, its
            // off-road parts in their own colour.
            (Page::Sub(sub::Page::HostGpx), _) => crate::gpx_host::map(world),
            // An imported GPX's route, its off-road parts coloured (2.7).
            (Page::Sub(sub::Page::GpxPreview), _) => world
                .get_resource::<crate::gpx_preview::GpxPreviewMenu>()
                .and_then(|m| {
                    let imperial = settings(world)
                        .get("display.units")
                        .is_ok_and(|v| v.to_string() == "imperial");
                    ocw_client::menu::gpx_preview::map(&m.state, imperial)
                }),
            (Page::Sub(p), Some(h)) => ocw_client::menu::history::map(p, h),
            _ => None,
        },
        // The month grid (spec §14 Phase 9 S9a).
        calendar: match page {
            Page::Sub(p @ sub::Page::Calendar(c)) => Some(ocw_client::menu::calendar::view(
                &c,
                calendar_info(world),
                &sub_rows(world, p),
            )),
            _ => None,
        },
        scope: false,
        // World → Regions: docked right, the globe beside it (spec 4.7.4).
        // Docked right beside the globe; without it (a phone in
        // portrait) the panel stays where every page is.
        dock_right: matches!(page, Page::Sub(p) if crate::regions::with_globe(p))
            && crate::regions::globe_shown(world),
        strip: None,
        // The room's list, at the left of its wall.
        list: (page == Page::Room).then(|| crate::room::list_rows(menu)),
        over_cover: page == Page::WaitTrainer
            || (page == Page::LoadingRide
                && world
                    .get_resource::<crate::start_cover::StartCover>()
                    .is_some_and(|c| c.covered())),
        companion: None,
        things: if page == Page::Room {
            crate::open_rooms::things(world, menu)
        } else {
            Vec::new()
        },
        spots: Vec::new(),
    };
    crate::open_rooms::dress(world, menu, &mut view);
    crate::planned::dress(world, menu, &mut view);
    crate::where_to_ride::dress(world, menu, &mut view);
    // The calendar's title is its month.
    if let Some(c) = &view.calendar {
        view.title = c.title.clone();
    }
    // A text field's cursor letter and hint (spec 3.2.1 *Text fields*).
    crate::text_entry::apply_view(world, &mut view);
    // The loading strip in the start room (spec 3.2.8).
    if page == Page::LoadingRide
        && let Some(l) = world
            .get_resource::<crate::room::RoomPages>()
            .and_then(|p| p.loading.as_ref())
    {
        view.status = l.line();
        view.strip = Some(ocw_render::menu::MenuStrip {
            fraction: l.fraction,
        });
        view.wide = true;
    }
    // The echo test page (spec 7.1.14): its live status, the server
    // test's lines and the meters; wide, so the strips' labels fit.
    if page == Page::Sub(sub::Page::EchoTest) {
        view.status = crate::echo_test::status(world);
        view.text = crate::echo_test::text(world);
        view.scope = true;
        view.wide = true;
    }
    view
}

/// The trust pages' status, text and large fingerprint (spec §4.7).
fn trust_view(world: &World, menu: &Menu, page: Page) -> (String, Vec<String>, Vec<String>) {
    use ocw_client::menu::trust as t;
    let empty = crate::trust::TrustedKeys::default();
    let keys = world
        .get_resource::<crate::trust::TrustedKeys>()
        .unwrap_or(&empty);
    match page {
        Page::ConfirmTrust => match world
            .get_resource::<crate::trust::TrustDialog>()
            .and_then(|d| d.request.as_ref().map(|r| (r, d.shared)))
        {
            Some((r, shared)) => (
                t::dialog_status(r),
                t::dialog_text(r, shared),
                t::dialog_emphasis(r),
            ),
            None => (
                String::new(),
                vec!["No world is waiting for a decision.".into()],
                Vec::new(),
            ),
        },
        Page::ConfirmForget => match t::pending_key(menu.pending(), &keys.keys.keys) {
            Some(k) => (
                format!("'{}' (unverified name)", k.name),
                Vec::new(),
                k.fingerprint().lines(t::GROUPS_PER_LINE),
            ),
            None => Default::default(),
        },
        Page::Sub(p @ ocw_client::menu::pages::Page::TrustedKey(_)) => (
            String::new(),
            Vec::new(),
            t::key_emphasis(p, &keys.keys.keys),
        ),
        _ => Default::default(),
    }
}

pub(crate) fn write_view(world: &mut World) {
    crate::where_to_ride::prepare(world);
    // Values changed by the menu's commands (or the console) show at once.
    let new = world.resource_scope(|world, mut state: Mut<MenuState>| {
        state.menu.refresh(&|p| sub_rows(world, p));
        view_of(world, &state.menu)
    });
    world.resource_mut::<MenuView>().set_if_neq(new);
    // The text fields' items (the browser's page raises the phone's
    // keyboard on a touch there; none while the on-screen arrows show).
    let rows = if world.resource::<MenuView>().grid.is_some() {
        Vec::new()
    } else {
        world.resource::<MenuState>().menu.text_rows()
    };
    world
        .resource_mut::<crate::text_entry::TextRows>()
        .set_if_neq(crate::text_entry::TextRows(rows));
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_render::console::ConsoleCorePlugin;

    /// The menu alone over a stepped local server, as `platform`.
    fn app(platform: Platform) -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, ConsoleCorePlugin))
            .init_resource::<ButtonInput<KeyCode>>()
            .insert_resource(UiPlatform(platform))
            .insert_resource(RideView::new(ocw_world::Route::test_loop()))
            .add_plugins((
                crate::settings::SettingsPlugin,
                crate::weather::WeatherPlugin,
                crate::timemachine::TimeMachinePlugin,
                crate::riders_page::RidersPagePlugin,
                MenuPlugin,
            ));
        app.update();
        app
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

    /// Workshop → Character (spec §14 Phase 4, 4N N10): the same pages and
    /// rows in both apps (one model, B6), each change a `character` line.
    #[test]
    fn the_character_pages_are_the_same_in_both_apps() {
        let desktop = app(Platform::Desktop);
        let browser = app(Platform::Browser);
        let workshop = sub_rows(browser.world(), sub::Page::Workshop);
        // Its Character row opens the dressing room in both apps (4C
        // *Dressing room*, v7.96: one place for the rider's look).
        for world in [desktop.world(), browser.world()] {
            assert!(
                sub_rows(world, sub::Page::Workshop)
                    .iter()
                    .any(|r| r.confirm == Some(sub::Activate::Run(sub::DRESSING_ROOM_LINE.into()))),
                "the Workshop page's Character row opens the dressing room"
            );
        }
        let _ = workshop;
        for page in std::iter::once(sub::Page::Character).chain(ocw_client::menu::character::PAGES)
        {
            let d = sub_rows(desktop.world(), page);
            let b = sub_rows(browser.world(), page);
            assert!(!d.is_empty(), "{page:?}");
            assert_eq!(d, b, "{page:?}");
            for r in &d {
                for line in [&r.left, &r.right].into_iter().flatten() {
                    assert!(line.starts_with("character "), "{page:?}: {line}");
                }
            }
        }
    }

    /// Settings → Devices: the rows from the app's devices (spec 3.2.1
    /// *Devices*; one Devices menu, 2026-12-11): a row per role, the
    /// search lists the devices, Trainer shows what is connected and its
    /// settings.
    #[test]
    fn the_devices_pages_come_from_the_apps_devices() {
        use ocw_client::menu::devices::{DevicesInfo, Entry, Link, Role, Scan};
        let mut app = app(Platform::Desktop);
        // Nothing yet: the roles not set, the search; its list: scan, "no
        // devices".
        let home = sub_rows(app.world(), sub::Page::Devices);
        let labels: Vec<&str> = home.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(
            labels,
            ["Trainer", "Heart rate", "Steering", "Search for devices"]
        );
        let rows = sub_rows(app.world(), sub::Page::DeviceSearch);
        assert_eq!(rows[0].label, "Scan for devices");
        assert_eq!(rows[1].label, "No devices yet");
        app.world_mut().resource_mut::<DevicesMenu>().0 = DevicesInfo {
            scan: Scan::Scanning { left_s: 4 },
            entries: vec![Entry {
                id: "hci0/dev_00_00_00_00_00_01".into(),
                name: "KICKR".into(),
                role: Role::Trainer,
                rssi: Some(-58),
                link: Link::Connected("Wahoo KICKR".into()),
                remembered: true,
                heart_rate: None,
                cadence: None,
                reading: None,
                calibration: None,
                trainer: None,
            }],
            ..Default::default()
        };
        let rows = sub_rows(app.world(), sub::Page::DeviceSearch);
        assert_eq!(rows[0].label, "Stop the scan");
        assert_eq!(rows[1].label, "KICKR");
        assert_eq!(
            rows[1].confirm,
            Some(sub::Activate::Open(sub::Page::Device(0)))
        );
        let home = sub_rows(app.world(), sub::Page::Devices);
        assert_eq!(home[0].value.as_deref(), Some("KICKR, connected"));
        // Devices → Trainer: the trainer (its page), then its settings.
        let trainer = sub_rows(app.world(), sub::Page::Trainer);
        assert_eq!(trainer[0].label, "KICKR");
        assert_eq!(
            trainer[0].confirm,
            Some(sub::Activate::Open(sub::Page::Device(0)))
        );
        assert!(trainer.iter().any(|r| r.label == "Difficulty (%)"));
        // Steering: none yet, the search.
        let steering = sub_rows(app.world(), sub::Page::Steering);
        assert_eq!(steering[0].label, "No steering device");
        assert!(!sub_rows(app.world(), sub::Page::Device(0)).is_empty());
        assert!(sub_rows(app.world(), sub::Page::Device(1)).is_empty());
    }

    #[test]
    fn the_browser_menu_has_no_quit_and_its_own_captures() {
        let mut app = app(Platform::Browser);
        tap(&mut app, KeyCode::Escape);
        let v = view(&app);
        assert!(v.open);
        assert_eq!(
            v.items,
            [
                "Resume", "Ride", "World", "Workshop", "Navi", "Settings", "Captures"
            ]
        );
        // Captures: screenshot, video, FIT, the folder, full screen.
        tap(&mut app, KeyCode::ArrowUp);
        tap(&mut app, KeyCode::Enter);
        let v = view(&app);
        assert_eq!(v.title, "Captures");
        assert_eq!(v.items.len(), 6);
        assert!(v.items[2].contains("FIT"));
        assert_eq!(v.items[4], "Full screen");
        // Back; the workshop is locked (Q5).
        tap(&mut app, KeyCode::Escape);
        for _ in 0..3 {
            tap(&mut app, KeyCode::ArrowUp);
        }
        tap(&mut app, KeyCode::Enter);
        let v = view(&app);
        assert_eq!(v.title, "Workshop");
        assert!(v.text[0].contains("log in"), "{:?}", v.text);
        assert_eq!(v.items, ["Back"]);
    }

    /// Settings → Account in both apps: signed out one generic *Sign in*
    /// (the server's page offers the ways, 9.1.1, 2026-12-01) – and on the
    /// desktop the code –, a note without provider names; signed in
    /// *Manage account* and *Sign out*; at most six rows (the ten-foot
    /// rule).
    #[test]
    fn the_account_page_has_one_generic_sign_in() {
        use ocw_client::account::{AccountInfo, AccountState, Provider};
        for platform in [Platform::Desktop, Platform::Browser] {
            let mut app = app(platform);
            app.world_mut().resource_mut::<AccountMenu>().0 = AccountInfo {
                issuer: Some("https://accounts.example.org/id".into()),
                providers: Some(vec![Provider::Google, Provider::Password]),
                ..Default::default()
            };
            // Find the Account page from the top (at most three clicks).
            let mut found = None;
            'search: for a in 0..12 {
                for b in 0..12 {
                    for c in 0..12 {
                        for path in [&[a][..], &[a, b], &[a, b, c]] {
                            let mut m = Menu::for_platform(platform);
                            m.apply(Action::Open);
                            for &i in path {
                                m.apply(Action::Click(i));
                            }
                            if m.page() == Some(Page::Sub(sub::Page::Account)) {
                                found = Some(m);
                                break 'search;
                            }
                        }
                    }
                }
            }
            let m = found.expect("the Account page");
            let v = view_of(app.world(), &m);
            assert!(
                v.text[0].starts_with("Sign in to keep your rider, bikes and hearts"),
                "{platform:?}: {:?}",
                v.text
            );
            for p in Provider::EVERY {
                assert!(v.text.iter().all(|t| !t.contains(p.name())), "{:?}", v.text);
                assert!(
                    v.items.iter().all(|t| !t.contains(p.name())),
                    "{:?}",
                    v.items
                );
            }
            let rows = sub_rows(app.world(), sub::Page::Account);
            let labels: Vec<_> = rows.iter().map(|r| r.label.as_str()).collect();
            assert_eq!(labels[0], "Sign in", "{platform:?}");
            assert_eq!(
                labels.contains(&"Sign in on a phone (kiosk)"),
                platform == Platform::Desktop,
                "{labels:?}"
            );
            assert!(
                labels.contains(&"Sign in with a code"),
                "{platform:?}: {labels:?}"
            );
            assert!(rows.len() <= 6, "{labels:?}");
            // Signed in: the server's account page and sign out.
            app.world_mut().resource_mut::<AccountMenu>().0.state = AccountState::SignedIn {
                name: "Ada Rider".into(),
                providers: vec![Provider::Google],
            };
            let rows = sub_rows(app.world(), sub::Page::Account);
            let labels: Vec<_> = rows.iter().map(|r| r.label.as_str()).collect();
            assert_eq!(
                labels[..3],
                ["Signed in", "Manage account", "Sign out"],
                "{labels:?}"
            );
            assert!(rows.len() <= 6, "{labels:?}");
            // The note asks to sign in only while signed out (found by the
            // e-mail sign-in's run, 2026-12-06).
            let v = view_of(app.world(), &m);
            assert!(
                v.text.iter().all(|t| !t.starts_with("Sign in to keep")),
                "{platform:?}: {:?}",
                v.text
            );
        }
    }

    /// World → Download worlds: the page docks beside the globe and the
    /// boundaries' attribution is on the globe's bar; without the globe (a
    /// phone in portrait) the page is not docked and its status line says
    /// the attribution (spec 4.7.4 R-2).
    #[test]
    fn the_regions_page_keeps_its_attribution_without_the_globe() {
        use crate::globe::GlobeView;
        let mut app = app(Platform::Browser);
        let mut m = Menu::for_platform(Platform::Browser);
        m.apply(Action::Open);
        m.apply(Action::OpenSub(sub::Page::Regions));
        assert_eq!(m.page(), Some(Page::Sub(sub::Page::Regions)));
        let attribution = ocw_client::menu::regions::ATTRIBUTION;
        app.world_mut().insert_resource(GlobeView {
            shown: true,
            ..Default::default()
        });
        let v = view_of(app.world(), &m);
        assert!(!v.status.contains(attribution), "{:?}", v.status);
        assert!(v.dock_right, "beside the globe");
        app.world_mut().resource_mut::<GlobeView>().shown = false;
        let v = view_of(app.world(), &m);
        assert!(v.status.contains(attribution), "{:?}", v.status);
        // (The phone's picture had the docked panel off the screen.)
        assert!(!v.dock_right, "no globe: not docked");
    }

    /// The browser's own pages fit a 16:9 window with their text, like
    /// the desktop's (`menu::tests` in the desktop app).
    #[test]
    fn the_browser_pages_fit_a_16_9_window() {
        use ocw_render::menu::{PANEL_MAX_VH, fitted_paragraphs, page_height_vh};
        let app = app(Platform::Browser);
        for path in [&[][..], &[6], &[3], &[1], &[4], &[5]] {
            let mut m = Menu::for_platform(Platform::Browser);
            m.apply(Action::Open);
            for &i in path {
                m.apply(Action::Click(i));
            }
            let v = view_of(app.world(), &m);
            let h = page_height_vh(&v, 16.0 / 9.0, v.text.len());
            assert!(h <= PANEL_MAX_VH, "{}: {h:.1} vh", v.title);
            assert_eq!(
                fitted_paragraphs(&v, 16.0 / 9.0),
                v.text.len(),
                "{}",
                v.title
            );
        }
    }

    /// Graphics shows "Shadows: off on iOS (WebGL 2)" after Quality, with
    /// the reason in its text, only while the shadows are off (spec 14
    /// Phase 10, 10G).
    #[test]
    fn graphics_says_when_the_shadows_are_off() {
        use ocw_render::switches::{RenderSwitches, ShadowsOffWhy};
        let mut app = app(Platform::Browser);
        let shadows = |app: &App| {
            sub_rows(app.world(), sub::Page::Graphics)
                .into_iter()
                .position(|r| r.label == "Shadows")
        };
        assert_eq!(shadows(&app), None);
        app.world_mut().insert_resource(RenderSwitches {
            no_shadow: true,
            shadows_off_why: ShadowsOffWhy::IosWebKit,
            ..Default::default()
        });
        let rows = sub_rows(app.world(), sub::Page::Graphics);
        let at = shadows(&app).expect("a Shadows row");
        assert_eq!(row_setting(&rows[at - 1]), Some("display.quality"));
        assert_eq!(rows[at].value.as_deref(), Some("off on iOS (WebGL 2)"));
        let text = page_text(app.world(), Page::Sub(sub::Page::Graphics));
        assert!(
            text.iter()
                .any(|t| t.contains("closed the page on an iPhone")),
            "{text:?}"
        );
    }

    /// With the own ride photos off (10G: iOS WebKit with WebGL 2),
    /// Graphics → Ride photographer and My photographer say "off on iOS
    /// (WebGL 2)" and the page's text says why; without, the settings'
    /// values as before.
    #[test]
    fn the_photographer_rows_say_when_photos_are_off() {
        use crate::photographer::PhotosOff;
        let mut app = app(Platform::Browser);
        let value = |app: &App, page: sub::Page, label: &str| {
            sub_rows(app.world(), page)
                .into_iter()
                .find(|r| r.label == label)
                .and_then(|r| r.value)
        };
        assert_eq!(
            value(&app, sub::Page::Graphics, "Ride photographer").as_deref(),
            Some("on")
        );
        app.world_mut().insert_resource(PhotosOff::IosWebKit);
        assert_eq!(
            value(&app, sub::Page::Graphics, "Ride photographer").as_deref(),
            Some("off on iOS (WebGL 2)")
        );
        assert_eq!(
            value(&app, sub::Page::Photographer, "My photographer").as_deref(),
            Some("off on iOS (WebGL 2)")
        );
        // The others' row keeps its value.
        assert!(value(&app, sub::Page::Photographer, "Other riders' photographers").is_some());
        let text = page_text(app.world(), Page::Sub(sub::Page::Photographer));
        assert!(
            text.iter().any(
                |t| t.contains("taking the first photo closed the page on an iPhone")
                    && t.contains("photos=1")
            ),
            "{text:?}"
        );
    }

    #[test]
    fn the_desktop_menu_keeps_quit() {
        let mut app = app(Platform::Desktop);
        tap(&mut app, KeyCode::Escape);
        assert_eq!(view(&app).items.last().unwrap(), "Quit");
    }

    /// How a menu walk is driven: the keys, a pad's D-pad and South, or
    /// taps on the rows in a phone's room (touch mode pages earlier, spec
    /// 3.2.2).
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum By {
        Keys,
        Pad,
        Touch,
    }

    fn pad_tap(app: &mut App, button: GamepadButton) {
        let world = app.world_mut();
        let mut q = world.query::<&mut Gamepad>();
        q.single_mut(world).unwrap().digital_mut().press(button);
        app.update();
        let world = app.world_mut();
        let mut q = world.query::<&mut Gamepad>();
        let mut pad = q.single_mut(world).unwrap();
        pad.digital_mut().release(button);
        pad.digital_mut().clear();
        app.update();
    }

    /// Opens the menu and goes along `path` (each step: the item whose
    /// label starts with it, turning a paged list's pages on the way),
    /// checking the ten-foot rule on every page; returns the view.
    fn walk(app: &mut App, by: By, path: &[&str]) -> MenuView {
        use ocw_client::menu::model::MAX_ITEMS;
        match by {
            By::Pad => pad_tap(app, GamepadButton::Start),
            By::Keys | By::Touch => tap(app, KeyCode::Escape),
        }
        for step in path {
            for _ in 0..8 {
                let v = view(app);
                assert!(
                    v.open && v.items.len() <= MAX_ITEMS,
                    "{by:?}: {:?}",
                    v.items
                );
                let at = |p: &str| v.items.iter().position(|i| i.starts_with(p));
                let (i, found) = match at(step) {
                    Some(i) => (i, true),
                    None => (
                        at("Next (")
                            .unwrap_or_else(|| panic!("{by:?}: no {step} in {:?}", v.items)),
                        false,
                    ),
                };
                match by {
                    By::Touch => {
                        app.world_mut()
                            .resource_mut::<MenuPointer>()
                            .0
                            .push(MenuPointerEvent::Click(i));
                        app.update();
                    }
                    By::Keys | By::Pad => {
                        let (n, key, button) = if i >= v.focused {
                            (i - v.focused, KeyCode::ArrowDown, GamepadButton::DPadDown)
                        } else {
                            (v.focused - i, KeyCode::ArrowUp, GamepadButton::DPadUp)
                        };
                        for _ in 0..n {
                            if by == By::Keys {
                                tap(app, key);
                            } else {
                                pad_tap(app, button);
                            }
                        }
                        assert_eq!(view(app).focused, i, "{by:?}: {step}");
                        if by == By::Keys {
                            tap(app, KeyCode::Enter);
                        } else {
                            pad_tap(app, GamepadButton::South);
                        }
                    }
                }
                if found {
                    break;
                }
            }
        }
        view(app)
    }

    /// Spec 3.4.2 Q1 (2026-12-01): Traffic is on the World page (next to
    /// Time and Weather), the heart-rate sensor under Settings → Trainer –
    /// in both apps, by keys, by a pad and by touch (a phone's room), every
    /// page within the ten-foot rule; Settings has no Traffic or
    /// heart-rate item any more.
    #[test]
    fn traffic_is_under_world_and_the_heart_rate_sensor_under_trainer() {
        for platform in [Platform::Desktop, Platform::Browser] {
            for by in [By::Keys, By::Pad, By::Touch] {
                let fresh = || {
                    let mut app = app(platform);
                    app.insert_resource(MenuHooks {
                        rows: |w, p| {
                            (p == sub::Page::WorldHome).then(|| {
                                sub::world_home_rows(
                                    &world_home("Test loop"),
                                    &w.resource::<TimeMachine>().0,
                                    &w.resource::<WeatherMenu>().0,
                                )
                            })
                        },
                        ..MenuHooks::default()
                    });
                    app.world_mut().spawn(Gamepad::default());
                    if by == By::Touch {
                        app.insert_resource(ocw_render::menu::MenuFit {
                            room: Some(5),
                            ..Default::default()
                        });
                    }
                    app.update();
                    app
                };
                let what = format!("{platform:?} by {by:?}");
                let v = walk(&mut fresh(), by, &["World"]);
                assert_eq!(v.title, "World", "{what}");
                // (In the phone's room the browser's World page – with
                // Regions, spec 4.7.4 R-2 – is paged: Traffic on its
                // second page, reached below.)
                assert!(
                    by == By::Touch || v.items.iter().any(|i| i.starts_with("Traffic:  ")),
                    "{what}: the World page's Traffic row shows the master switch: {:?}",
                    v.items
                );
                let v = walk(&mut fresh(), by, &["World", "Traffic"]);
                assert_eq!(v.title, "Traffic", "{what}");
                // (Paged in the phone's room: the master switch first.)
                assert!(
                    v.items.iter().any(|i| i.starts_with("Traffic:  "))
                        && (by == By::Touch || v.items.iter().any(|i| i.starts_with("Aircraft"))),
                    "{what}: {:?}",
                    v.items
                );
                let v = walk(&mut fresh(), by, &["Settings"]);
                assert!(
                    !v.items.iter().any(
                        |i| i.starts_with("Heart-rate") || i.to_lowercase().contains("traffic")
                    ),
                    "{what}: {:?}",
                    v.items
                );
                // Settings → Devices → Heart rate (one Devices menu,
                // 2026-12-11).
                let v = walk(&mut fresh(), by, &["Settings", "Devices", "Heart rate"]);
                assert_eq!(v.title, "Heart rate", "{what}");
                assert!(
                    v.items.iter().any(|i| i.starts_with("Discover sensors")),
                    "{what}: {:?}",
                    v.items
                );
            }
        }
        // The pages' parents (tabs): Traffic under World, the sensor under
        // Devices, the world's details under About this place, the places
        // under Where to ride (spec 4.7.5 E6).
        assert_eq!(sub::Page::Traffic.parent(), Some(sub::Page::WorldHome));
        assert_eq!(sub::Page::HeartRate.parent(), Some(sub::Page::Devices));
        assert_eq!(sub::Page::WorldInfo.parent(), Some(sub::Page::PlaceInfo));
        assert_eq!(sub::Page::PlaceInfo.parent(), Some(sub::Page::Worlds));
        // Devices, Trainer and Display within the ten-foot rule; Display
        // has no Traffic row any more.
        let app = app(Platform::Browser);
        let devices = sub_rows(app.world(), sub::Page::Devices);
        assert!(devices.len() <= 6, "{devices:?}");
        assert!(
            devices
                .iter()
                .any(|r| r.confirm == Some(sub::Activate::Open(sub::Page::HeartRate)))
        );
        let trainer = sub_rows(app.world(), sub::Page::Trainer);
        assert!(trainer.len() <= 6, "{trainer:?}");
        let display = sub_rows(app.world(), sub::Page::Display);
        assert!(display.len() <= 6, "{display:?}");
        assert!(display.iter().all(|r| r.label != "Traffic"));
    }

    #[test]
    fn browser_settings_pages_leave_out_what_it_does_not_have() {
        let mut app = app(Platform::Browser);
        tap(&mut app, KeyCode::Escape);
        // Settings: no Riders (no profiles for the anonymous rider).
        for _ in 0..5 {
            tap(&mut app, KeyCode::ArrowDown);
        }
        tap(&mut app, KeyCode::Enter);
        let v = view(&app);
        assert_eq!(v.title, "Settings");
        assert_eq!(
            v.items,
            [
                "Account",
                "Controls, input mapping",
                "Devices",
                "Audio, voice",
                "Display",
                "Back"
            ]
        );
        // Display → Graphics without fullscreen (B7: fullscreen moved
        // there).
        let rows = |app: &App, p| sub_rows(app.world(), p);
        let display = rows(&app, sub::Page::Display);
        assert!(!display.is_empty());
        let graphics = rows(&app, sub::Page::Graphics);
        assert!(
            graphics
                .iter()
                .any(|r| row_setting(r) == Some("display.quality"))
        );
        assert!(
            display
                .iter()
                .chain(&graphics)
                .all(|r| row_setting(r) != Some("display.fullscreen"))
        );
        // God mode's rows are there (spec §14 Phase 13 G5: the browser
        // flies too), on Controls -> Unicorn mode (M9: Controls is full).
        let controls = rows(&app, sub::Page::Controls);
        let unicorn_row = Some(sub::Activate::Open(sub::Page::UnicornControls));
        assert!(controls.iter().any(|r| r.confirm == unicorn_row));
        // Touch and unicorn: the touch rows with haptics (spec 3.2.3 TS6),
        // the unicorn's on a page of their own (the ten-foot rule).
        let touch = rows(&app, sub::Page::UnicornControls);
        assert!(touch.len() <= 6, "ten-foot limit: {}", touch.len());
        assert!(
            touch
                .iter()
                .any(|r| row_setting(r) == Some("controls.touch"))
        );
        // The hand and haptics on their own page (spec 3.2.2: touch mode
        // took a row).
        let hand_row = Some(sub::Activate::Open(sub::Page::TouchHand));
        assert!(touch.iter().any(|r| r.confirm == hand_row));
        let hand = rows(&app, sub::Page::TouchHand);
        for key in ["controls.touch_hand", "controls.haptics"] {
            assert!(hand.iter().any(|r| row_setting(r) == Some(key)), "{key}");
        }
        assert_eq!(
            sub::Page::TouchHand.parent(),
            Some(sub::Page::UnicornControls)
        );
        let flight_row = Some(sub::Activate::Open(sub::Page::UnicornFlight));
        assert!(touch.iter().any(|r| r.confirm == flight_row));
        let unicorn = rows(&app, sub::Page::UnicornFlight);
        for key in [
            "controls.god_flight",
            "controls.invert_y",
            "controls.touchpad_look",
            "controls.touchpad_reverse",
        ] {
            assert!(unicorn.iter().any(|r| row_setting(r) == Some(key)), "{key}");
        }
        assert_eq!(
            sub::Page::UnicornFlight.parent(),
            Some(sub::Page::UnicornControls)
        );
        let desktop = for_platform(
            sub::rows(
                sub::Page::Graphics,
                &Settings::default(),
                &Riders::default(),
            ),
            Platform::Desktop,
        );
        assert!(
            desktop
                .iter()
                .any(|r| row_setting(r) == Some("display.fullscreen"))
        );
    }

    /// The user (2026-11-19): damage has its row in the Settings section
    /// of both apps – Settings → Controls, beside Collisions – and the
    /// separate damage-indicator switch is gone from every page.
    #[test]
    fn damage_is_reachable_from_settings_in_both_apps() {
        for platform in [Platform::Desktop, Platform::Browser] {
            let mut app = app(platform);
            tap(&mut app, KeyCode::Escape);
            for _ in 0..5 {
                tap(&mut app, KeyCode::ArrowDown);
            }
            tap(&mut app, KeyCode::Enter);
            let v = view(&app);
            assert_eq!(v.title, "Settings", "{platform:?}");
            assert!(
                v.items.iter().any(|i| i == "Controls, input mapping"),
                "{platform:?}"
            );
            let controls = sub_rows(app.world(), sub::Page::Controls);
            assert!(controls.len() <= 6, "the ten-foot rule: {controls:?}");
            let i = controls
                .iter()
                .position(|r| row_setting(r) == Some("ride.damage"))
                .unwrap_or_else(|| panic!("{platform:?}: no Damage row"));
            assert_eq!(controls[i].label, "Damage");
            assert_eq!(row_setting(&controls[i - 1]), Some("ride.collisions"));
            // Chaotic bots moved to the bots and aids page.
            let aids = sub_rows(app.world(), sub::Page::RidingAids);
            assert!(
                aids.iter()
                    .any(|r| row_setting(r) == Some("ride.chaotic_bots"))
            );
            for p in sub::Page::TABS.into_iter().chain([
                sub::Page::RidingAids,
                sub::Page::Hud,
                sub::Page::Accessibility,
            ]) {
                assert!(
                    sub_rows(app.world(), p)
                        .iter()
                        .all(|r| row_setting(r) != Some("display.damage")),
                    "{p:?}"
                );
            }
        }
    }

    #[test]
    fn a_setting_row_changes_the_setting_through_the_console() {
        let mut app = app(Platform::Browser);
        tap(&mut app, KeyCode::Escape);
        for _ in 0..5 {
            tap(&mut app, KeyCode::ArrowDown);
        }
        tap(&mut app, KeyCode::Enter);
        // Display: the first row is the HUD switch.
        // (Account comes first since the sign-in, spec §9.1.)
        for _ in 0..4 {
            tap(&mut app, KeyCode::ArrowDown);
        }
        tap(&mut app, KeyCode::Enter);
        assert_eq!(view(&app).title, "Display");
        // HUD: its own page (the HUD switch, the navigation map, …).
        tap(&mut app, KeyCode::Enter);
        assert_eq!(view(&app).title, "HUD");
        assert_eq!(view(&app).items[0], "HUD:  < on >");
        tap(&mut app, KeyCode::ArrowRight);
        app.update();
        let us = app.world().resource::<UserSettings>();
        assert_eq!(us.value("display.hud").as_bool(), Some(false));
    }
}
