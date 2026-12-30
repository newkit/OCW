//! OCW Workshop – the workshop and the dressing room in the browser on
//! their own (spec 14 Phase 4, 4Q): the page opens straight into the
//! workshop scene (the bike on the stand: frames, parts, wheels, paint; the
//! garage on the wall; the wallet) or the dressing room (`?open=mirror`:
//! the character, the kit and the jersey designer), with the rider
//! profiles, settings and sign-in in the menu. No world, game server,
//! simulation, devices, sky or weather: only the rider and bike models and
//! the workshop's room, so the download is smaller than the browser app's.
//!
//! One client (4Q, 4O part 3): everything here is the shared `ocw-ui`
//! (the workshop, the character editor, the riders' commands, the menu,
//! the settings) and its browser glue `ocw_ui::browser` (sign-in, the
//! account's workshop, the page's storage) – this crate only puts them
//! together:
//!
//! - **Signed in:** the account's garage, wallet and owned parts and its
//!   rider, over the same public account interface as the browser app;
//!   purchases are actions the account checks.
//! - **Signed out:** the rider profiles and a local wallet (1,000 ♥ to
//!   start, the game's prices) in the page's `localStorage`
//!   ([`ocw_ui::browser::storage`]); a reload keeps them.
//! - **The menu** (Esc, or leaving the scene): Workshop, Dressing room,
//!   Riders, Settings (Account, Controls, Display) – the shared menu with
//!   the workshop app's own pages
//!   (`ocw_client::menu::model::WORKSHOP_TOP_ITEMS`).
//!
//! The page (`web/index.html`) loads the WebGPU or the WebGL 2 module like
//! the browser app's; `window.ocw.console(line)` runs a console line and
//! `window.ocw.state()` returns the app's state as JSON (the browser test).

use bevy::prelude::*;
use ocw_client::quality::{DeviceInfo, GpuApi};
use ocw_render::console::{ConsoleCorePlugin, ConsoleState};
use ocw_render::quality::{PHONE_POINT_SHADOW_PX, PHONE_SHADOW_MAP_PX, RenderQuality};
use ocw_ui::browser::account::{AccountStart, WebAccountPlugin};
use ocw_ui::browser::storage::PageStorage;
use ocw_ui::browser::workshop::WebWorkshopPlugin;
use ocw_ui::menu::{MenuHooks, MenuState, WorkshopAppMenu};
use ocw_ui::profiles::RiderProfiles;
use ocw_ui::quality::QualityContext;
use ocw_ui::settings::UserSettings;
use ocw_ui::workshop::WorkshopState;
use ocw_ui::{Platform, UiPlatform};

#[path = "../../desktop/src/build_id.rs"]
mod build_id;

/// The page's title and the app's name.
pub const TITLE: &str = "OCW Workshop";

/// This build's id, the browser app's text for the same build:
/// version, commit, "web" and the GPU API (`ocw-web`'s `build_id`, without
/// its "preview" suffix), e.g. `0.2.14-9d969b2d web WebGPU`.
pub fn build_id() -> String {
    format!(
        "{} web {}",
        build_id::build_id(
            env!("CARGO_PKG_VERSION"),
            env!("OCW_COMMIT"),
            cfg!(debug_assertions)
        ),
        if cfg!(feature = "webgl2") {
            "WebGL2"
        } else if cfg!(feature = "webgpu") {
            "WebGPU"
        } else {
            "native"
        }
    )
}

/// The build id shown small in the upper left corner (the ride app's text;
/// the lower right is under the workshop's hint bar, the upper right is the
/// wallet; empty: not shown).
#[derive(Resource, Debug, Clone, PartialEq, Eq)]
pub struct VersionLabel(pub String);

/// Marks the corner text.
#[derive(Component)]
pub struct VersionText;

/// The corner text: small, faint, at the top left (the dark banner above the
/// wall; the door and the wallet sit lower and at the right), above the
/// workshop's panels.
fn spawn_version_label(mut commands: Commands, label: Res<VersionLabel>) {
    commands.spawn((
        Node {
            position_type: PositionType::Absolute,
            top: px(4),
            left: px(6),
            ..default()
        },
        GlobalZIndex(200),
        Text::new(label.0.clone()),
        TextFont {
            font_size: 11.0.into(),
            ..default()
        },
        TextColor(Color::srgba(1.0, 1.0, 1.0, 0.45)),
        bevy::picking::Pickable::IGNORE,
        ocw_render::workshop::KeepInWorkshop,
        VersionText,
    ));
}

/// The canvas the page gives the app (`web/index.html`).
pub const CANVAS_ID: &str = "ocw-workshop-canvas";

/// The `localStorage` key of the settings: the browser app's, so both
/// apps on one site share them.
pub const SETTINGS_KEY: &str = "ocw-settings";

/// Which scene the page opens (`open=`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Open {
    /// The workshop: the stand, the wall of bikes, the bench.
    #[default]
    Workshop,
    /// The dressing room: the mirror, the character and the kit.
    Mirror,
}

impl Open {
    /// The console lines that open the scene.
    pub fn commands(self) -> &'static [&'static str] {
        match self {
            Self::Workshop => &["workshop.ride_window off", "workshop open"],
            Self::Mirror => &[
                "workshop.ride_window off",
                "workshop open",
                "workshop mirror",
            ],
        }
    }
}

/// The page's options (its query).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PageOptions {
    pub open: Open,
    /// `return=` as given (percent-decoded), not yet checked: the account
    /// page's address, see [`resolve_return`].
    pub return_to: Option<String>,
    /// `noshadow=1` / `noshadow=0`: no shadow maps anywhere / shadow maps
    /// also on iOS WebKit with WebGL 2 ([`shadows_off`]); `None`: the
    /// platform's default.
    pub noshadow: Option<bool>,
}

/// The address the page goes back to (`return=`, accepted: this page's
/// origin or the accounts server's, [`ocw_ui::browser::return_url`]); Back
/// and leaving the scene go there instead of opening the menu.
#[derive(Resource, Debug, Clone, Default, PartialEq, Eq)]
pub struct ReturnTo {
    pub back: Option<String>,
    /// Why `return=` was refused.
    pub refused: Option<String>,
    left: bool,
}

/// `return=` checked against the page's origin and the accounts server.
pub fn resolve_return(options: &PageOptions, page_origin: &str, issuer: Option<&str>) -> ReturnTo {
    match options.return_to.as_deref() {
        None => ReturnTo::default(),
        Some(r) => match ocw_ui::browser::return_url::resolve_return(r, page_origin, issuer) {
            Ok(back) => ReturnTo {
                back: Some(back),
                ..default()
            },
            Err(e) => ReturnTo {
                refused: Some(e),
                ..default()
            },
        },
    }
}

/// Reads the page's query: `open=workshop|mirror|dressing-room`,
/// `noshadow=0|1`; the
/// accounts server's `auth=` is read by the sign-in
/// ([`ocw_ui::browser::account::page_issuer`]). Unknown values are
/// reported, never fatal.
pub fn parse_query(query: &str) -> (PageOptions, Vec<String>) {
    let mut o = PageOptions::default();
    let mut warnings = Vec::new();
    for (k, v) in query
        .trim_start_matches('?')
        .split('&')
        .filter_map(|kv| kv.split_once('='))
    {
        if k == "return" && !v.trim().is_empty() {
            o.return_to = Some(ocw_ui::browser::return_url::percent_decode(v.trim()));
        }
        if k == "noshadow" {
            match v.trim() {
                "1" => o.noshadow = Some(true),
                "0" => o.noshadow = Some(false),
                other => warnings.push(format!("noshadow={other}: unknown (0 or 1)")),
            }
        }
        if k == "open" {
            match v.trim().to_ascii_lowercase().as_str() {
                "workshop" | "garage" => o.open = Open::Workshop,
                "mirror" | "dressing-room" | "dressing" => o.open = Open::Mirror,
                other => warnings.push(format!("open={other}: unknown (workshop or mirror)")),
            }
        }
    }
    (o, warnings)
}

/// The accounts server the page names in its `config.json` (`signin`): as
/// the browser app's page configuration – no file or no key: the public
/// server; an empty value: none (sign-in off).
pub fn page_signin(config_json: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(config_json).unwrap_or_default();
    match v.get("signin").and_then(|s| s.as_str()) {
        None => Some(ocw_client::public::PUBLIC_ACCOUNT_SERVER.to_owned()),
        Some(s) => Some(s.trim().trim_end_matches('/').to_owned()).filter(|s| !s.is_empty()),
    }
}

/// The app's shared parts, without a window or a renderer (the page adds
/// those; the headless tests run this alone with `MinimalPlugins`).
pub struct WorkshopAppPlugin {
    pub open: Open,
    /// Where the rider profiles, the local wallet and the settings are
    /// kept: the page's `localStorage` (tests: a memory map).
    pub storage: PageStorage,
    /// `return=` checked ([`resolve_return`]).
    pub back: ReturnTo,
}

impl Plugin for WorkshopAppPlugin {
    fn build(&self, app: &mut App) {
        if !app.world().contains_resource::<ConsoleState>() {
            app.add_plugins(ConsoleCorePlugin);
        }
        // The browser's menu, with the workshop app's own pages; the rider
        // profiles there (the Riders page) and their commands apply at once
        // (no ride to wait for).
        if !app.world().contains_resource::<VersionLabel>() {
            app.insert_resource(VersionLabel(build_id()));
        }
        app.add_systems(Startup, spawn_version_label);
        app.insert_resource(UiPlatform(Platform::Browser))
            .insert_resource(WorkshopAppMenu)
            .insert_resource(ocw_ui::rider_commands::RidersApplyNow)
            .insert_resource(MenuHooks {
                riders: |world| world.get_resource::<RiderProfiles>().map(|r| &r.riders),
                ..MenuHooks::default()
            })
            .insert_resource(self.storage.clone())
            .insert_resource(self.back.clone());
        if !app.world().contains_resource::<UserSettings>() {
            let store = Box::new(self.storage.text(SETTINGS_KEY));
            let (settings, warnings) = UserSettings::load(Some(store));
            for w in warnings {
                warn!("settings: {w}");
            }
            app.insert_resource(settings);
        }
        if !app.world().contains_resource::<AccountStart>() {
            app.insert_resource(AccountStart::default());
        }
        // The quality preset as in the browser app (4Q, the phone's
        // memory): `auto` by the page's GPU API and device – Low on WebGL 2
        // and on phones (no MSAA, the small decoration), the desktop's
        // WebGPU High as before; `display.quality` and `quality` choose.
        if !app.world().contains_resource::<QualityContext>() {
            app.insert_resource(QualityContext::default());
        }
        app.add_plugins(ocw_ui::quality::QualityPlugin);
        app.add_plugins(ocw_ui::settings::SettingsPlugin)
            // The workshop with the browser's account and, signed out, the
            // page's storage (4Q); first, so the riders are there.
            .add_plugins(WebWorkshopPlugin {
                local: true,
                local_wallet: true,
            })
            .add_plugins(ocw_ui::rider_commands::RiderCommandsPlugin)
            .add_plugins(ocw_ui::menu::MenuPlugin)
            .add_plugins(WebAccountPlugin);
        let open = self.open;
        app.add_systems(
            Startup,
            move |settings: Res<UserSettings>, mut console: ResMut<ConsoleState>| {
                for line in settings.startup_commands(Platform::Browser) {
                    console.queue(line);
                }
                for line in open.commands() {
                    console.queue(*line);
                }
            },
        )
        .add_systems(
            Update,
            (
                // (Before the lines run: between the menu's own and its
                // turn no other line can slip in.)
                (page_console, back_to_the_menu)
                    .chain()
                    .before(ocw_render::console::RunConsoleLines),
                leave_to_return,
                open_page,
            ),
        )
        .add_systems(Last, publish);
    }
}

/// Console lines from the page (`window.ocw.console(line)`), until a
/// frame runs them.
static PAGE_CONSOLE: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Queues a console line from the page.
pub fn queue_console(line: &str) {
    PAGE_CONSOLE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(line.to_owned());
}

fn page_console(mut console: ResMut<ConsoleState>) {
    for line in std::mem::take(&mut *PAGE_CONSOLE.lock().unwrap_or_else(|e| e.into_inner())) {
        console.queue(line);
    }
}

/// Opens the page the app asked for (the door's "Go Ride!": the ride app,
/// in this tab) – once; the browser's own navigation does the rest.
fn open_page(mut navigation: ResMut<ocw_ui::workshop::PageNavigation>) {
    #[cfg(target_arch = "wasm32")]
    if let Some(url) = navigation.0.take()
        && let Some(w) = web_sys::window()
    {
        let _ = w.location().assign(&url);
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = &mut navigation; // tests read the request
}

/// Frames with neither the scene nor the menu open before the menu opens
/// (the app has nothing else to show; "Go Ride!" and Back leave the scene).
pub const EMPTY_FRAMES: u32 = 20;

/// Opens the menu when the scene closed and nothing is shown.
fn back_to_the_menu(
    mut frames: Local<u32>,
    workshop: Option<Res<WorkshopState>>,
    menu: Option<Res<MenuState>>,
    mut console: ResMut<ConsoleState>,
    back: Res<ReturnTo>,
) {
    // Opened from the account page: leaving goes back there instead.
    if back.back.is_some() {
        return;
    }
    let shown =
        workshop.is_some_and(|w| w.scene.is_some()) || menu.is_some_and(|m| m.menu.is_open());
    // (A line that waits may open the scene in this very frame: the menu
    // would lie over it.)
    if shown || !console.is_idle() {
        *frames = 0;
        return;
    }
    *frames += 1;
    if *frames == EMPTY_FRAMES {
        console.queue("menu open");
    }
}

/// Opened from the account page (`return=`): once the scene has been
/// open, leaving it (Back, Esc, the scene's back) asks the page to go back
/// to that address – the browser's own navigation does the rest. "Go
/// Ride!" stays the ride app.
fn leave_to_return(
    mut seen: Local<bool>,
    workshop: Option<Res<WorkshopState>>,
    mut back: ResMut<ReturnTo>,
    mut navigation: ResMut<ocw_ui::workshop::PageNavigation>,
) {
    let open = workshop.is_some_and(|w| w.scene.is_some());
    if open {
        *seen = true;
    } else if *seen
        && !back.left
        && let Some(url) = back.back.clone()
    {
        back.left = true;
        navigation.0 = Some(url);
    }
}

/// The app's state as `window.ocw.state()` returns it.
static STATE_JSON: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// The last published state (JSON).
pub fn state_json() -> String {
    STATE_JSON.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// The app's state: the scene (open, which view, the
/// parts of the bike or the rider on the window), the rider and its look, the wallet
/// (balance, account or local, the bikes, the worn kit), the account, the
/// menu and the console's last lines – for the browser test and the page.
pub fn state(world: &World) -> serde_json::Value {
    let rider = ocw_ui::profiles::local_rider(world);
    let ws = world.get_resource::<WorkshopState>();
    let garage = ws.and_then(|s| s.wallet.get(&rider.name));
    let view = world.get_resource::<ocw_render::workshop::WorkshopView>();
    let menu = world.get_resource::<MenuState>();
    let account = world.get_resource::<ocw_ui::browser::account::WebAccount>();
    serde_json::json!({
        "app": TITLE,
        "open": ws.is_some_and(|s| s.scene.is_some()),
        "view": ws.and_then(|s| s.scene.as_ref()).map(|s| format!("{:?}", s.view())),
        "connecting": ws.is_some_and(|s| s.connecting),
        "parts": view.map(|v| v.parts.iter().map(|p| serde_json::json!({
            "label": p.label,
            "at": p.screen.map(|p| [p.x, p.y]),
        })).collect::<Vec<_>>()),
        // The open page of the panel (4T); what a press can hit now (name →
        // left, top, width, height in window logical px).
        "page": view.and_then(ocw_ui::workshop::page_json),
        "targets": world
            .get_resource::<ocw_render::workshop::WorkshopDrawn>()
            .map(|d| d.targets.iter().cloned().collect::<std::collections::BTreeMap<_, _>>()),
        // A loading mark must never count as a finished picture in a screenshot.
        "pictures": world.get_resource::<ocw_render::thumbs::Thumbnails>().map(|t| serde_json::json!({
            "limit": t.cache.capacity(),
            "cached": t.cache.len(),
            "queued": t.cache.queued(),
            "rendering": t.cache.rendering(),
            "renders": t.cache.renders,
        })),
        "shown_number": view
            .and_then(|v| v.rider.as_ref())
            .map(|r| r.look.design.number),
        // The door's "Go Ride!" on the window (logical px), if shown.
        "go_ride": view.and_then(|v| v.go_ride_at).map(|p| [p.x, p.y]),
        "rider": serde_json::to_value(&rider).unwrap_or_default(),
        "riders": world.get_resource::<RiderProfiles>().map(|p| {
            p.riders.riders.iter().map(|r| r.name.clone()).collect::<Vec<_>>()
        }),
        "wallet": ws.map(|s| serde_json::json!({
            "balance": s.wallet.balance(&rider.name),
            "account": s.wallet.is_account(),
            "active_bike": garage.map(|g| g.active.clone()),
            "bikes": garage.map(|g| g.bikes.iter().map(|b| b.id.clone()).collect::<Vec<_>>()),
            "kit": garage.map(|g| g.kit_ids()),
            "parts": garage.map(|g| g.part_ids(g.active_bike())),
        })),
        // The cheapest priced part and kit item the active bike can take
        // (the tests buy them).
        "offers": garage.map(|g| serde_json::json!({
            "part": cheapest(g, false).map(|p| &p.id),
            "kit": cheapest(g, true).map(|p| &p.id),
        })),
        "signed_in": account.and_then(|a| match &a.state {
            ocw_client::account::AccountState::SignedIn { name, .. } => Some(name.clone()),
            _ => None,
        }),
        "issuer": account.and_then(|a| a.issuer.clone()),
        "return": world.get_resource::<ReturnTo>().map(|r| serde_json::json!({
            "back": r.back,
            "refused": r.refused,
        })),
        "menu": menu.map(|m| serde_json::json!({
            "open": m.menu.is_open(),
            "items": m.menu.labels(),
        })),
        "log": world.get_resource::<ConsoleState>().map(|c| {
            c.log().iter().rev().take(30).rev().cloned().collect::<Vec<_>>()
        }),
    })
}

/// The cheapest priced part (`kit`: kit item) on sale that fits `g`'s
/// active bike – no frame, no item that covers others, none owned.
pub fn cheapest(
    g: &ocw_ui::workshop::wallet::Garage,
    kit: bool,
) -> Option<&'static ocw_assets::parts::Part> {
    let bike = g.active_bike();
    let owned: Vec<String> = if kit { g.kit_ids() } else { g.part_ids(bike) };
    ocw_assets::shipped::catalogue()
        .parts
        .iter()
        .filter(|p| p.hearts > 0 && p.slot.is_kit() == kit && p.covers.is_empty())
        .filter(|p| p.slot != ocw_assets::parts::Slot::Frame)
        .filter(|p| !owned.contains(&p.id))
        .filter(|p| ocw_ui::workshop::wallet::fits(p, bike))
        .min_by_key(|p| (p.hearts, p.id.clone()))
}

fn publish(world: &mut World) {
    let s = state(world).to_string();
    *STATE_JSON.lock().unwrap_or_else(|e| e.into_inner()) = s;
}

/// This build's GPU API for the quality preset (the native tests count as
/// the WebGPU build, the page's default).
pub fn gpu_api() -> GpuApi {
    if cfg!(feature = "webgl2") {
        GpuApi::WebGl2
    } else {
        GpuApi::WebGpu
    }
}

/// What a phone's page asks of the renderer's memory (4Q *The phone's
/// memory*; the browser app's phone mode): the iPhone's WebKit held 313 MB
/// of GPU memory in the dressing room, 710 MB at the start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhoneMemory {
    /// A phone or tablet (iOS WebKit, a mobile browser, a coarse pointer).
    pub phone: bool,
    /// The sun's and the stand spot's shadow map at most this (`None`: the
    /// preset's; Bevy's 2048² on the desktop).
    pub shadow_map_cap: Option<usize>,
    /// The point lights' shadow cube (`None`: Bevy's 1024² × 6, 24 MB –
    /// none of the room's point lights casts a shadow).
    pub point_shadow_px: Option<usize>,
}

/// [`PhoneMemory`] for the page's device: phones get the 1024² shadow map
/// and a tiny point shadow cube; desktops and big screens as before.
pub fn phone_memory(device: &DeviceInfo) -> PhoneMemory {
    let phone = device.ios || device.handheld();
    PhoneMemory {
        phone,
        shadow_map_cap: phone.then_some(PHONE_SHADOW_MAP_PX),
        point_shadow_px: phone.then_some(PHONE_POINT_SHADOW_PX),
    }
}

/// Why the page draws no shadow maps (`None`: it draws them): on iOS /
/// iPadOS WebKit with the WebGL 2 build by default, as the browser app
/// (spec 14 Phase 10, 10G), unless `noshadow=0`; anywhere with
/// `noshadow=1`. The user's iPhone, 2026-12-19: with the stand's spot
/// casting its shadow, dark blocks with straight, jumping edges flickered
/// over the floor below and right of the stand (the last tiles of the
/// picture: iOS WebKit's WebGL 2 shadow pass, the same that closed the
/// browser app's page in 10G). The workshop had opened in the browser
/// app before (v10.77), whose iOS default had kept its shadows off.
pub fn shadows_off(
    device: &DeviceInfo,
    api: GpuApi,
    noshadow: Option<bool>,
) -> Option<ocw_render::switches::ShadowsOffWhy> {
    use ocw_render::switches::ShadowsOffWhy;
    match noshadow {
        Some(true) => Some(ShadowsOffWhy::Switch),
        Some(false) => None,
        None => (device.ios && api == GpuApi::WebGl2).then_some(ShadowsOffWhy::IosWebKit),
    }
}

/// The renderer's switches of the page ([`shadows_off`]): the browser
/// app's `ocw_render::switches`, which keep every light's shadow maps off
/// frame after frame (the room's spot is spawned when the scene opens).
pub fn add_render_switches(app: &mut App, off: Option<ocw_render::switches::ShadowsOffWhy>) {
    use ocw_render::switches::{IOS_SHADOWS_WHY, RenderSwitches, ShadowsOffWhy, SwitchesPlugin};
    app.insert_resource(RenderSwitches {
        no_shadow: off.is_some(),
        shadows_off_why: off.unwrap_or_default(),
        ..default()
    })
    .add_plugins(SwitchesPlugin);
    if off == Some(ShadowsOffWhy::IosWebKit) {
        app.add_systems(Startup, || {
            info!("shadows off on {IOS_SHADOWS_WHY} (the stand's shadow flickered on an iPhone); noshadow=0 turns them on")
        });
    }
}

/// The menu's own camera (while the scene is closed).
#[derive(Component, Debug)]
pub struct MenuCamera;

/// The menu camera while the scene is `scene_open`: off (the scene's
/// camera draws the menu then; two cameras on the window took two depth
/// targets), and the scene camera's MSAA (`ocw_render::workshop::
/// scene_msaa`: the preset's, none on WebGL 2).
pub fn menu_camera_plan(
    scene_open: bool,
    preset: bevy::render::view::Msaa,
    on_gl: bool,
) -> (bool, bevy::render::view::Msaa) {
    (
        !scene_open,
        ocw_render::workshop::scene_msaa(Some(preset), on_gl).0,
    )
}

fn menu_camera(
    mut commands: Commands,
    quality: Option<Res<RenderQuality>>,
    gl: Option<Res<ocw_render::webgl::OnWebGl>>,
    view: Option<Res<ocw_render::workshop::WorkshopView>>,
    mut cams: Query<(Entity, &mut Camera, Option<&bevy::render::view::Msaa>), With<MenuCamera>>,
) {
    let preset = quality.map(|q| q.0.msaa()).unwrap_or_default();
    let (active, msaa) = menu_camera_plan(
        view.is_some_and(|v| v.open),
        preset,
        gl.is_some_and(|g| g.0),
    );
    for (e, mut cam, has) in &mut cams {
        if cam.is_active != active {
            cam.is_active = active;
        }
        if has != Some(&msaa) {
            commands.entity(e).insert(msaa);
        }
    }
}

/// The page's app: Bevy on the page's canvas with the workshop's drawing
/// (the room, the riders' and bikes' models and materials, the menu, the
/// fonts) and [`WorkshopAppPlugin`] – none of the world's renderers.
pub fn app(options: PageOptions, back: ReturnTo, start: AccountStart) -> App {
    let mut app = App::new();
    let device = ocw_ui::browser::page::device_info();
    let memory = phone_memory(&device);
    let no_shadows = shadows_off(&device, gpu_api(), options.noshadow);
    app.add_plugins(
        DefaultPlugins
            .set(WindowPlugin {
                primary_window: Some(Window {
                    title: TITLE.into(),
                    canvas: Some(format!("#{CANVAS_ID}")),
                    // The page's size from the first frame (4Q, the
                    // phone's memory): Bevy's default 1280 × 720 at an
                    // iPhone's pixel ratio made 3840 × 2160 targets with
                    // 4× MSAA, ~600 MB of GPU memory for the first frames.
                    resolution: ocw_ui::browser::page::initial_resolution(),
                    fit_canvas_to_parent: true,
                    prevent_default_event_handling: true,
                    ..default()
                }),
                ..default()
            })
            .set(bevy::log::LogPlugin {
                filter: ocw_render::webgl::log_filter(),
                ..default()
            })
            // Everything the app loads is embedded: no `.meta` requests.
            .set(AssetPlugin {
                meta_check: bevy::asset::AssetMetaCheck::Never,
                ..default()
            }),
    )
    .insert_resource(ClearColor(Color::srgb(0.11, 0.12, 0.14)))
    .add_plugins((
        ConsoleCorePlugin,
        ocw_render::font::UiFontPlugin,
        ocw_render::hud_fit::HudFitPlugin,
        ocw_render::safe_area::SafeAreaPlugin,
        ocw_render::access::AccessPlugin,
        ocw_render::webgl::WebGlPlugin,
        ocw_render::gear::GearMaterialPlugin,
        ocw_render::workshop::WorkshopPlugin,
        ocw_render::menu::MenuPlugin,
    ))
    // The menu's camera while the scene is closed (the scene has its own).
    .add_systems(Startup, |mut commands: Commands| {
        commands.spawn((Camera2d, MenuCamera));
    })
    .add_systems(PostUpdate, menu_camera)
    // The preset on the renderer (the sun's map within the cap).
    .add_plugins(ocw_render::quality::QualityPlugin)
    .insert_resource(ocw_render::quality::ShadowMapCap(memory.shadow_map_cap))
    .insert_resource(QualityContext {
        api: gpu_api(),
        device,
        xr: None,
        xr_level: None,
        xr_offered: None,
    })
    .add_systems(Startup, || info!("{TITLE} {} starting", build_id()))
    .insert_resource(start)
    .add_plugins(WorkshopAppPlugin {
        open: options.open,
        storage: PageStorage::local(),
        back,
    });
    add_render_switches(&mut app, no_shadows);
    if let Some(size) = memory.point_shadow_px {
        app.insert_resource(bevy::light::PointLightShadowMap { size });
    }
    if memory.phone {
        // The GL renderer also uses this budget on larger devices. A phone
        // using WebGPU still has the same limit on pictures (4T).
        app.world_mut()
            .resource_mut::<ocw_render::thumbs::Thumbnails>()
            .cache
            .set_cap(ocw_render::thumbs::CACHE_SIZE_GL);
        app.add_systems(Startup, move || {
            info!(
                "phone memory: shadow map at most {}², point shadow cube {}²",
                memory.shadow_map_cap.unwrap_or_default(),
                memory.point_shadow_px.unwrap_or_default()
            )
        });
    }
    app
}

/// The entry point the wasm-bindgen glue calls when the module is loaded.
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen(start)]
pub fn start() {
    let query = web_sys::window()
        .and_then(|w| w.location().search().ok())
        .unwrap_or_default();
    // The page's configuration (index.html puts config.json there).
    let config = web_sys::window()
        .and_then(|w| js_sys::Reflect::get(&w, &"ocwConfig".into()).ok())
        .and_then(|v| v.as_string())
        .unwrap_or_default();
    let signin = page_signin(&config);
    let (query, account_start) = ocw_ui::browser::account::start_page(&query, signin.as_deref());
    let (options, warnings) = parse_query(&query);
    let page_origin = web_sys::window()
        .and_then(|w| w.location().origin().ok())
        .unwrap_or_default();
    let back = resolve_return(&options, &page_origin, account_start.issuer.as_deref());
    let mut warnings = warnings;
    warnings.extend(back.refused.clone());
    let mut app = app(options, back, account_start);
    for w in warnings {
        warn!("page options: {w}");
    }
    app.run();
}

/// `window.ocw.console(line)`: runs a console command.
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen(js_name = console)]
pub fn page_console_line(line: &str) {
    queue_console(line);
}

/// `window.ocw.state()`: the app's state as JSON ([`state`]).
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen(js_name = state)]
pub fn page_state() -> String {
    state_json()
}

/// `window.ocw.wasmMemory()`: the wasm memory in bytes (it never shrinks;
/// the phone budget's test, `scripts/diag-workshop-memory.py`).
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen(js_name = wasmMemory)]
pub fn page_wasm_memory() -> f64 {
    use wasm_bindgen::JsCast;
    wasm_bindgen::memory()
        .dyn_into::<js_sys::WebAssembly::Memory>()
        .ok()
        .and_then(|m| m.buffer().dyn_into::<js_sys::ArrayBuffer>().ok())
        .map_or(0.0, |b| f64::from(b.byte_length()))
}

/// `window.ocw.gpuAllocated()`: the GPU memory the renderer allocated
/// (the vendored `bevy_render`'s count, as the browser app's) as JSON:
/// `{"textures":…,"texture_bytes":…,"buffers":…,"buffer_bytes":…,
/// "total":…,"peak":…}` (bytes).
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen(js_name = gpuAllocated)]
pub fn page_gpu_allocated() -> String {
    gpu_allocated_json(&bevy::render::render_resource::gpu_allocated())
}

/// [`page_gpu_allocated`]'s JSON.
pub fn gpu_allocated_json(a: &bevy::render::render_resource::GpuAllocated) -> String {
    serde_json::json!({
        "textures": a.textures,
        "texture_bytes": a.texture_bytes,
        "buffers": a.buffers,
        "buffer_bytes": a.buffer_bytes,
        "total": a.total_bytes(),
        "peak": a.peak_bytes,
    })
    .to_string()
}

/// `window.ocw.gpuTextures()`: the biggest live textures (JSON list of
/// "12.0 MB 1170×1266 Rgba8UnormSrgb MSAA×4", biggest first).
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen(js_name = gpuTextures)]
pub fn page_gpu_textures() -> String {
    let lines: Vec<String> = bevy::render::render_resource::gpu_allocated::largest_textures(12)
        .into_iter()
        .map(|(b, what)| format!("{:.1} MB {what}", b as f64 / 1048576.0))
        .collect();
    serde_json::to_string(&lines).unwrap_or_else(|_| "[]".into())
}

#[cfg(test)]
mod tests;
