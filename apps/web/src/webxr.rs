//! WebXR in the browser app (spec §14 Phase 14, 14I W1 – W3; feature
//! `webxr`): the Bevy side of the immersive session that `web/ocw-xr.js`
//! runs.
//!
//! The page steps the app from the session's frames (it runs the window's
//! `requestAnimationFrame` callbacks – winit's redraw, so Bevy's update –
//! inside each XR frame) and hands over the frame's poses and the
//! controllers first (`window.ocw.xrFrame`, `window.ocw.xrPads`). Here,
//! while the session shows frames, two eye cameras draw the scene side by
//! side into the canvas – each with its view's projection
//! (`ocw_render::vr::EyeProjection`, shared with the desktop's VR) and
//! pose, where the layer's viewport says – and the chase camera rests; the
//! page then copies the canvas into the layer's framebuffer. When the
//! session ends the eyes go and the chase camera draws again.
//!
//! The rig (14I Q8, decided (a): `local-floor`): the reference space's
//! floor is the road under the bike, so the real floor is the game floor
//! and the headset's height is the rider's real eye height; the head where
//! the session started (the anchor; `recentre` takes a new one) is put on
//! the local rider's seated eye point – the saddle at the height the rider
//! profile gives (`AvatarRig::eye_point`) – and turned with the bike's
//! heading (never pitched or rolled, comfort). With `local` only (no
//! floor) the anchor's height goes to that eye point. Without a rider
//! (unicorn flight) the chase camera is the eye point.
//!
//! W2 (the desktop VR work of branch `agent/vr-x1` reused,
//! `ocw-render::vr`, `ocw-xr`):
//! - **the bike computer on the bars** instead of the flat HUD: the eyes
//!   see the render layer `ocw_render::vr::VR_LAYER`, where the GPS unit
//!   sits on the local bike's out-front mount (power, speed, cadence, heart
//!   rate, grade, distance, time, the next turn, the profile, the bridge's
//!   state and the frame time);
//! - **no flat UI over the eyes**: during the session the default UI
//!   camera is ours ([`XrUiCamera`]), drawing into a picture, not the
//!   canvas – so the HUD is never drawn into an eye; while the in-game menu
//!   is open the picture is a panel in the world ahead of the rider
//!   ([`XrMenuPanel`]), otherwise the camera rests;
//! - the own head stays hidden in the session (v5.77);
//! - **the Touch controllers** (`oculus-touch-v2` WebXR gamepads, spec 14A)
//!   as the desktop VR mode's gamepad (`xr::PadReader` → `ocw_xr::
//!   controllers` → `ocw_render::vr::controllers`): the right stick rides,
//!   the left stick's sideways flicks are the junction exits (Delete /
//!   Page Down), its press the menu, B back, A confirm / autodrive, the
//!   grips recentre; the controllers are drawn at their grips;
//! - **the page's log on a panel** (`ocw_ui::vr_log`; hold the right
//!   stick's click): the HTML log window is not seen in the headset.
//!
//! W3: on a Quest 1 (`ocw_xr::headset::from_user_agent`) `auto` quality is
//! the `quest1` level for the session ([`xr_quality`]; the page asks
//! `window.ocw.xrLayer` for the layer's render scale and foveation before
//! it creates the layer), and the frame time is on the bike computer.

use bevy::camera::visibility::{RenderLayers, VisibilitySystems};
use bevy::camera::{RenderTarget, Viewport};
use bevy::light::SimulationLightSystems;
use bevy::prelude::*;
use bevy::render::render_resource::TextureFormat;
use bevy::transform::TransformSystems;
use bevy::window::PrimaryWindow;
use ocw_client::quality::{
    DeviceInfo, GpuApi, QualitySetting, XrHeadset, XrLayer, resolve_session,
};
use ocw_render::camera::{FollowCamera, RiderHead};
use ocw_render::menu::MenuView;
use ocw_render::quality::QualityLevel;
use ocw_render::riders::{Avatar, AvatarRig};
use ocw_render::vr::{EyeProjection, VR_LAYER, VrSession};
use ocw_ui::vr_log::{LogTail, VrLog, VrLogPanel, VrLogPlugin, VrLogSource};

use crate::xr::{self, Anchor, FrameStats, PadReader, Space, XrEvent, XrFrame, XrPad, XrState};

/// What the page sent since the last update (frames, controllers and
/// session events; wasm has one thread, the lock is never contended).
#[derive(Default)]
struct Inbox {
    frame: Option<Result<XrFrame, String>>,
    pads: Option<Result<Vec<XrPad>, String>>,
    events: Vec<(String, String)>,
}

static INBOX: std::sync::Mutex<Inbox> = std::sync::Mutex::new(Inbox {
    frame: None,
    pads: None,
    events: Vec::new(),
});

/// The state as JSON for the page (`window.ocw.xr()`).
static JSON: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// What `auto` quality decides by, for the page's layer options before a
/// session exists (`window.ocw.xrLayer`).
#[allow(clippy::type_complexity)]
static QUALITY: std::sync::Mutex<
    Option<(QualitySetting, GpuApi, DeviceInfo, Option<QualityLevel>)>,
> = std::sync::Mutex::new(None);

/// The page's frame data (`window.ocw.xrFrame(Float32Array)`).
pub fn page_frame(data: &[f32]) {
    INBOX.lock().expect("not poisoned").frame = Some(xr::parse_frame(data));
}

/// The page's controllers (`window.ocw.xrPads(Float32Array)`, before each
/// frame's `xrFrame`).
pub fn page_pads(data: &[f32]) {
    INBOX.lock().expect("not poisoned").pads = Some(xr::parse_pads(data));
}

/// A session event from the page (`window.ocw.xrEvent(name, detail)`).
pub fn page_event(name: &str, detail: &str) {
    INBOX
        .lock()
        .expect("not poisoned")
        .events
        .push((name.to_owned(), detail.to_owned()));
}

/// `window.ocw.xr()`: the session's state, the frames, the eyes, timing.
pub fn page_json() -> String {
    JSON.lock().expect("not poisoned").clone()
}

/// The headset a user agent names, as the quality sees it: the Quest 1,
/// another standalone headset (a Quest 2 / 3 / Pro, a Pico, any Android
/// device – `ocw_xr::headset::is_standalone`, or a browser that says it is
/// mobile), else a PC headset in a desktop browser.
pub fn headset_of(user_agent: &str, mobile: bool) -> XrHeadset {
    if ocw_xr::headset::from_user_agent(user_agent).id == ocw_xr::headset::QUEST_1.id {
        XrHeadset::Quest1
    } else if mobile || ocw_xr::headset::is_standalone(user_agent) {
        XrHeadset::Standalone
    } else {
        XrHeadset::Other
    }
}

/// `window.ocw.xrLayer(userAgent)`: the level a session on this headset
/// would run and the layer's options for it (14I W3), as JSON:
/// `{"level": "quest1", "scale": 0.8, "foveation": 1.0, "frame_rate": 72,
/// "headset": …}`.
pub fn page_layer(user_agent: &str) -> String {
    let (setting, api, device, xr_level) =
        QUALITY.lock().expect("not poisoned").clone().unwrap_or((
            QualitySetting::Auto,
            GpuApi::WebGl2,
            DeviceInfo::default(),
            None,
        ));
    let headset = headset_of(user_agent, device.mobile);
    let (level, reason) = resolve_session(setting, xr_level, api, &device, Some(headset));
    let layer = XrLayer::of(level);
    serde_json::json!({
        "level": level.name(),
        "reason": reason,
        "scale": layer.scale,
        "foveation": layer.foveation,
        "frame_rate": layer.frame_rate,
        "headset": headset_name(headset),
    })
    .to_string()
}

/// The headset's word in `window.ocw.xr()` and `xrLayer`.
pub fn headset_name(headset: XrHeadset) -> &'static str {
    match headset {
        XrHeadset::Quest1 => "quest1",
        XrHeadset::Standalone => "standalone",
        XrHeadset::Pc | XrHeadset::Other => "generic",
    }
}

/// Whether the page said the device is mobile (what `auto` decides by).
fn page_mobile() -> bool {
    QUALITY
        .lock()
        .expect("not poisoned")
        .as_ref()
        .is_some_and(|(_, _, d, _)| d.mobile)
}

/// The session as the app sees it.
#[derive(Resource, Default)]
pub struct WebXr {
    pub state: XrState,
    /// The latest frame (its views place the eyes).
    pub frame: Option<XrFrame>,
    /// Frames received / used to place the eyes this session.
    pub frames: u64,
    pub placed: u64,
    pub stats: FrameStats,
    /// The last refused frame or event (for the log and the test).
    pub last_error: Option<String>,
    /// Where the eyes were put last (world space; the test compares).
    pub eyes: Vec<(Vec3, Quat, [u32; 4])>,
    /// The page's last reason for not entering.
    pub failed: Option<String>,
    /// The reference space the browser gave (14I Q8: `local-floor`, else
    /// `local`).
    pub space: Space,
    /// The head where the session started (or was recentred): put on the
    /// rider's eye point. `None` until the first frame with a pose.
    pub anchor: Option<Anchor>,
    /// The local rider's saddle height and seated / standing eye heights
    /// above the road (m; for `window.ocw.xr()` and the headset run's
    /// report).
    pub saddle_m: Option<f32>,
    pub eye_seated_m: Option<f32>,
    pub eye_standing_m: Option<f32>,
    /// The headset's height above the floor in the last frame (m; with
    /// `local-floor` the rider's real eye height).
    pub head_m: Option<f32>,
    /// The eyes' middle above the road under the bike, and its distance
    /// across the ground from the rider's eye point (m; the test checks
    /// Q8 with them).
    pub eye_above_road_m: Option<f32>,
    pub eye_from_point_m: Option<f32>,
    /// The browser's user agent: which headset (14I W3). From the start
    /// ([`page_user_agent`]: the flat page asks too) and again with the
    /// page's `device` event at Enter VR.
    pub user_agent: String,
    /// The controllers of the last frame.
    pub pads: Vec<XrPad>,
    pub pad_reader: PadReader,
    /// Recentres this session (the squeeze, the grips, the headset's own).
    pub recentres: u32,
    /// Frames the warm-up eye drew before the session ([`XrWarmCamera`]),
    /// and when it drew last (s of the app's time).
    pub warm_frames: u32,
    pub warm_last_s: f32,
    /// Warm-up frames in a row drawn with nothing left to compile or to
    /// build ([`warm_step`]), and whether that reached
    /// [`WARM_CLEAR_FRAMES`] once: the page offers Enter VR only then
    /// ("Preparing the headset view …", spec 14I *The headset level*).
    pub warm_clear: u32,
    pub warm_ready: bool,
    /// Pipelines waiting and tiles in flight, as the warm-up saw them last.
    pub warm_pending: (usize, usize),
    /// Pipelines compiled since the app started, when the session started
    /// (the check that the warm-up left nothing to compile at Enter VR).
    pub compiled_at_start: Option<u64>,
}

/// An eye camera (index of the view).
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct XrEyeCamera(pub usize);

/// The warm-up eye (14I; the Quest 3 of 2026-12-09 stalled about 20 s
/// entering VR: some 25 pipelines compiled for the eyes, 0.5 – 1.4 s
/// each). The eyes share the chase camera's pipelines
/// (`ocw_render::vr`), but what the chase camera does not see – the VR
/// layer, a river behind – has none yet.
/// While VR is offered, this camera – an eye in all that decides the
/// variant (projection, layers, fog, exposure, MSAA, atmosphere, shadow
/// filter) – draws one small frame into a picture of its own every
/// [`WARM_EVERY_S`], from where the chase camera is: the variants compile
/// in the flat view (the new tiles' too), not at Enter VR.
#[derive(Component, Debug)]
pub struct XrWarmCamera;

/// How often the warm-up eye draws (s) …
pub const WARM_EVERY_S: f32 = 4.0;
/// … and until the view is ready the first time (one turn of the warm-up
/// eye in [`WARM_TURN`] steps every second).
pub const WARM_FIRST_EVERY_S: f32 = 1.0;
/// Its picture (px).
const WARM_PX: [u32; 2] = [64, 36];
/// The warm-up eye turns a quarter at each frame: what lies beside and
/// behind the chase camera (a river behind, the houses beside) gets its
/// pipelines too – an eye in the headset looks everywhere.
pub const WARM_TURN: u32 = 4;
/// The view is ready for the headset after this many warm-up frames in a
/// row with nothing to compile or build: a full turn.
pub const WARM_CLEAR_FRAMES: u32 = WARM_TURN;

/// One warm-up frame's verdict (spec 14I *The headset level*): `clear`
/// frames in a row so far, `pending` pipelines waiting, `tiles` being built
/// or uploaded, `world_waiting` the world package not there yet → the new
/// count (0 while anything is still to come).
pub fn warm_step(clear: u32, pending: usize, tiles: usize, world_waiting: bool) -> u32 {
    if pending == 0 && tiles == 0 && !world_waiting {
        clear.saturating_add(1)
    } else {
        0
    }
}

/// A root of the flat UI (the HUD, the menu) put away for the session
/// ([`park_flat_ui`]) with its display before.
#[derive(Component, Debug, Clone, Copy)]
pub struct XrParkedUi(pub Display);

/// Whether the flat UI is put away: in a session with the menu closed.
/// Nobody sees it then (its camera draws only while the menu is open),
/// but its 600 nodes were laid out every frame (the Quest 3 of 2026-12-11:
/// "transforms + visibility + UI layout" 56 ms a frame; spec 14I *The
/// headset level*).
pub fn flat_ui_parked(in_session: bool, menu_open: bool) -> bool {
    in_session && !menu_open
}

/// Puts the flat UI's roots away for the session ([`flat_ui_parked`]):
/// `Display::None`, so the layout skips them, their display kept in
/// [`XrParkedUi`] and given back when the menu opens or the session ends.
/// The panels with a camera of their own (the bike computer, the log) are
/// not the flat UI and stay.
#[allow(clippy::type_complexity)] // a Bevy system
fn park_flat_ui(
    mut commands: Commands,
    xr: Res<WebXr>,
    menu: Option<Res<MenuView>>,
    mut roots: Query<
        (Entity, &mut Node, Option<&XrParkedUi>),
        (Without<ChildOf>, Without<bevy::ui::UiTargetCamera>),
    >,
) {
    let park = flat_ui_parked(xr.state.in_session(), menu.is_some_and(|m| m.open));
    for (e, mut node, parked) in &mut roots {
        match (park, parked) {
            (true, None) => {
                commands.entity(e).insert(XrParkedUi(node.display));
                node.display = Display::None;
            }
            // Shown again by its owner meanwhile: away again.
            (true, Some(_)) if node.display != Display::None => node.display = Display::None,
            (false, Some(p)) => {
                node.display = p.0;
                commands.entity(e).remove::<XrParkedUi>();
            }
            _ => {}
        }
    }
}

/// The default UI camera during the session: the flat UI (the HUD, the
/// menu) draws into its picture, never into the canvas the eyes share; on
/// only while the menu is open, when the picture is the [`XrMenuPanel`].
#[derive(Component, Debug)]
pub struct XrUiCamera;

/// The menu's panel in the world (the UI camera's picture).
#[derive(Component, Debug)]
pub struct XrMenuPanel;

/// A part of a controller drawn at its grip: the hand and the part's place
/// in the grip's frame.
#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct XrController {
    pub hand: xr::Hand,
    pub offset: Transform,
}

/// The page log's lines for the panel in the headset
/// (`window.ocwLog.tail`, `web/ocw-log.js`).
fn page_log_tail(count: usize, back: usize) -> LogTail {
    parse_log_tail(&page_log_json(count as u32, back as u32))
}

#[cfg(target_arch = "wasm32")]
fn page_log_json(count: u32, back: u32) -> String {
    use wasm_bindgen::prelude::*;
    #[wasm_bindgen]
    extern "C" {
        #[wasm_bindgen(js_namespace = ["window", "ocwLog"], js_name = tail, catch)]
        fn tail(count: u32, back: u32) -> Result<String, JsValue>;
    }
    tail(count, back).unwrap_or_default()
}

/// No page outside the browser (the native tests).
#[cfg(not(target_arch = "wasm32"))]
fn page_log_json(_count: u32, _back: u32) -> String {
    String::new()
}

/// `window.ocwLog.tail`'s JSON; empty for anything else.
fn parse_log_tail(json: &str) -> LogTail {
    let v: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    let n = |k: &str| v[k].as_u64().unwrap_or(0);
    LogTail {
        added: n("added"),
        kept: n("kept") as usize,
        errors: n("errors") as usize,
        warnings: n("warnings") as usize,
        lines: v["lines"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|l| l.as_str().map(str::to_owned))
            .collect(),
    }
}

/// The browser's user agent (`""` outside a browser).
fn page_user_agent() -> String {
    #[cfg(target_arch = "wasm32")]
    let ua = web_sys::window()
        .and_then(|w| w.navigator().user_agent().ok())
        .unwrap_or_default();
    #[cfg(not(target_arch = "wasm32"))]
    let ua = String::new();
    ua
}

pub struct WebXrPlugin {
    /// The page's user agent ([`page_user_agent`]; tests give a headset's).
    pub user_agent: fn() -> String,
}

impl Default for WebXrPlugin {
    fn default() -> Self {
        Self {
            user_agent: page_user_agent,
        }
    }
}

impl Plugin for WebXrPlugin {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<ocw_render::vr::VrPlugin>() {
            app.add_plugins(ocw_render::vr::VrPlugin);
        }
        app.add_plugins(VrLogPlugin)
            .insert_resource(VrLogSource(page_log_tail));
        app.insert_resource(WebXr {
            user_agent: (self.user_agent)(),
            ..default()
        })
        .init_resource::<crate::XrCanvas>()
        .add_systems(First, take_inbox)
        .add_systems(
            Update,
            (
                vr_session,
                xr_canvas,
                xr_update_mode,
                xr_quality,
                park_flat_ui,
            )
                .chain(),
        )
        .add_systems(
            PostUpdate,
            // After the transforms (the bike's place this frame), before
            // the frusta and culling (the eyes' places this frame).
            (
                manage_eyes,
                place_eyes,
                place_controllers,
                warm_eye_pipelines,
                // Shared with the desktop's VR (`ocw_render::vr`).
                ocw_render::vr::copy_camera_look::<XrEyeCamera>,
                ocw_render::vr::copy_camera_look::<XrWarmCamera>,
                publish,
            )
                .chain()
                .after(TransformSystems::Propagate)
                // The panel placed before the laser pointer meets it.
                .before(ocw_render::vr::pointer::VrPointerSet)
                .before(VisibilitySystems::UpdateFrusta)
                // Cameras switched on or off here must be so before the
                // shadow cascades are built: they are built only for
                // active cameras, and the renderer unwraps a camera's
                // cascades (bevy_pbr light.rs: the chase camera switched
                // back on after the session panicked there).
                .before(SimulationLightSystems::UpdateDirectionalLightCascades),
        );
    }
}

/// Applies the page's events and takes its latest frame and controllers.
fn take_inbox(mut xr: ResMut<WebXr>, menu: Option<Res<MenuView>>) {
    let (frame, pads, events) = {
        let mut inbox = INBOX.lock().expect("not poisoned");
        (
            inbox.frame.take(),
            inbox.pads.take(),
            std::mem::take(&mut inbox.events),
        )
    };
    let menu_open = menu.is_some_and(|m| m.open);
    for (name, detail) in events {
        // A new anchor at the next frame (the page's Recentre, the
        // headset's own, a squeeze without buttons to read); the session's
        // state stays.
        if name == "recentre" {
            if xr.page_recentre(&detail, menu_open) {
                info!("xr: recentred ({detail})");
            }
            continue;
        }
        // The browser's user agent (the headset, 14I W3).
        if name == "device" {
            xr.user_agent = detail;
            continue;
        }
        let Some(event) = XrEvent::parse(&name, &detail) else {
            warn!("xr: unknown page event {name} {detail}");
            continue;
        };
        match xr.state.next(&event) {
            Ok(to) => {
                if to != xr.state {
                    info!("xr: {} → {} ({name} {detail})", xr.state.name(), to.name());
                }
                if to == XrState::Running && xr.state == XrState::Entering {
                    xr.stats.reset();
                    xr.frames = 0;
                    xr.placed = 0;
                    xr.recentres = 0;
                    xr.compiled_at_start = Some(ocw_render::switches::compiled_total());
                }
                if event == XrEvent::Started {
                    xr.space = Space::parse(&detail);
                    xr.anchor = None;
                }
                if let XrEvent::Failed(why) = &event {
                    xr.failed = Some(why.clone());
                }
                if to == XrState::Ended {
                    xr.frame = None;
                    xr.anchor = None;
                    xr.pads.clear();
                }
                xr.state = to;
            }
            Err(why) => debug!("{why}"),
        }
    }
    match pads {
        Some(Ok(p)) if xr.state.in_session() => xr.pads = p,
        Some(Ok(_)) => {}
        Some(Err(why)) => {
            if xr.last_error.as_deref() != Some(&why) {
                warn!("{why}");
            }
            xr.last_error = Some(why);
        }
        None => {}
    }
    match frame {
        Some(Ok(f)) if xr.state.in_session() => {
            xr.frames += 1;
            xr.stats.push(f.time_ms, f.previous_frame_ms);
            if xr.anchor.is_none() && !f.views.is_empty() {
                xr.anchor = Some(Anchor::from_viewer(f.viewer));
            }
            xr.head_m = (xr.space == Space::LocalFloor).then_some(f.viewer.position[1]);
            xr.frame = Some(f);
        }
        Some(Ok(_)) => {}
        Some(Err(why)) => {
            if xr.last_error.as_deref() != Some(&why) {
                warn!("{why}");
            }
            xr.last_error = Some(why);
        }
        None => {}
    }
}

/// The renderer's VR session (the bike computer, the controllers'
/// gamepad): shown, the controls hint, the status row, the controllers;
/// the controllers' recentre gesture taken back.
fn vr_session(
    time: Res<Time<Real>>,
    mut xr: ResMut<WebXr>,
    mut vr: ResMut<VrSession>,
    menu: Option<Res<MenuView>>,
    mut next_line_s: Local<f32>,
) {
    let shown = xr.state.in_headset() && xr.frame.is_some();
    if vr.shown != shown {
        vr.shown = shown;
    }
    if vr.controls_hint != xr::CONTROLS_HINT {
        vr.controls_hint = xr::CONTROLS_HINT.into();
    }
    vr.exits_on_left_stick = true;
    let menu_open = menu.is_some_and(|m| m.open);
    let xr = &mut *xr;
    vr.controllers = (xr.state.in_headset() && !xr.pads.is_empty())
        .then(|| xr.pad_reader.state(&xr.pads, menu_open));
    if vr.recentre_now {
        vr.recentre_now = false;
        if !menu_open {
            xr.anchor = None;
            xr.recentres += 1;
            info!("xr: recentred (both grips)");
        }
    }
    // The status row twice a second (a new text lays the screen out
    // again).
    let now = time.elapsed_secs();
    if shown && now >= *next_line_s {
        *next_line_s = now + 0.5;
        let link = xr::bridge_line(&crate::bridge::json());
        let frame = xr::frame_line(&xr.stats);
        if vr.link != link {
            vr.link = link;
        }
        if vr.frame != frame {
            vr.frame = frame;
        }
    }
}

/// 14I W3: during the session the canvas has the layer framebuffer's
/// pixels (`crate::XrCanvas`, applied by `crate::cap_pixel_ratio`; the
/// emulator's canvas is the layer, so there nothing changes) – within the
/// GPU's largest texture; the page's canvas again after it.
fn xr_canvas(
    xr: Res<WebXr>,
    device: Option<Res<bevy::render::renderer::RenderDevice>>,
    mut canvas: ResMut<crate::XrCanvas>,
) {
    let max_px = device.map_or(XR_CANVAS_MAX_PX, |d| d.limits().max_texture_dimension_2d);
    let want = match &xr.frame {
        Some(f) if xr.state.in_session() => crate::xr_canvas_size(f.framebuffer, max_px),
        _ => None,
    };
    if canvas.target != want {
        canvas.target = want;
    }
}

/// During the session the app updates and draws in every frame the page
/// gives it – the XR frames – also while the page has no focus (14I).
/// Bevy's default runs an unfocused window "reactive, low power": updates
/// woken by a timer, not by the window's animation frames, so they ran
/// outside the XR frames and their picture was gone (the canvas cleared)
/// by the XR frame's copy – the emulator's sessions after a reload
/// presented 0 of 300 frames inside the XR frames, all probes black; a
/// headset's immersive page may well count as unfocused. The settings
/// before the session come back after it.
fn xr_update_mode(
    xr: Res<WebXr>,
    settings: Option<ResMut<bevy::winit::WinitSettings>>,
    mut saved: Local<Option<bevy::winit::WinitSettings>>,
) {
    use bevy::winit::UpdateMode;
    let Some(mut settings) = settings else {
        return;
    };
    if xr.state.in_session() {
        if saved.is_none() {
            *saved = Some(settings.clone());
            info!("xr: the app updates in every XR frame, focused or not");
        }
        if settings.focused_mode != UpdateMode::Continuous
            || settings.unfocused_mode != UpdateMode::Continuous
        {
            settings.focused_mode = UpdateMode::Continuous;
            settings.unfocused_mode = UpdateMode::Continuous;
        }
    } else if let Some(before) = saved.take() {
        *settings = before;
    }
}

/// The canvas's largest side when the GPU's limit is not known (WebGL 2
/// guarantees 2048; every headset browser measured gives 4096 or more).
const XR_CANVAS_MAX_PX: u32 = 4096;

/// 14I W3: in a session on a Quest 1 `auto` quality is the `quest1`
/// level; after the session the flat view's level again. Also keeps what
/// `window.ocw.xrLayer` decides by.
fn xr_quality(world: &mut World) {
    let (in_session, offered, ua) = {
        let xr = world.resource::<WebXr>();
        let offered = !matches!(xr.state, XrState::Unknown | XrState::Unsupported);
        (xr.state.in_session(), offered, xr.user_agent.clone())
    };
    let Some(mut ctx) = world
        .get_resource::<ocw_ui::quality::QualityContext>()
        .cloned()
    else {
        return;
    };
    let setting = world
        .get_resource::<ocw_ui::quality::QualityChoice>()
        .map_or(QualitySetting::Auto, |c| c.setting);
    {
        let mut q = QUALITY.lock().expect("not poisoned");
        let want = (setting, ctx.api, ctx.device.clone(), ctx.xr_level);
        if q.as_ref() != Some(&want) {
            *q = Some(want);
        }
    }
    let headset = headset_of(&ua, ctx.device.mobile);
    let want = in_session.then_some(headset);
    // The flat page of a standalone headset (`QualityContext::shadows`).
    let offered = (offered && matches!(headset, XrHeadset::Quest1 | XrHeadset::Standalone))
        .then_some(headset);
    if ctx.xr == want && ctx.xr_offered == offered {
        return;
    }
    let session = ctx.xr != want;
    ctx.xr = want;
    ctx.xr_offered = offered;
    world.insert_resource(ctx);
    ocw_ui::quality::set_quality(world, setting);
    if !session {
        info!("xr: the flat page: {}", ocw_ui::quality::describe(world));
        return;
    }
    let level = world
        .get_resource::<ocw_ui::quality::QualityChoice>()
        .map(|c| (c.level, c.reason));
    info!(
        "xr: quality {} for the {}",
        level.map_or("?".into(), |(l, r)| format!("{l} ({r})")),
        if in_session { "session" } else { "flat view" }
    );
}

/// Two eye cameras while the session shows frames; none (and the chase
/// camera drawing) otherwise. During the session the flat UI's camera, the
/// menu's panel and the controllers are there too.
#[allow(clippy::too_many_arguments, clippy::type_complexity)] // a Bevy system
fn manage_eyes(
    mut commands: Commands,
    xr: Res<WebXr>,
    menu: Option<Res<MenuView>>,
    eyes: Query<Entity, With<XrEyeCamera>>,
    ui_cams: Query<(Entity, &mut Camera), (With<XrUiCamera>, Without<XrEyeCamera>)>,
    panels: Query<(Entity, &mut Visibility), (With<XrMenuPanel>, Without<RiderHead>)>,
    controllers: Query<Entity, With<XrController>>,
    mut follow: Query<
        &mut Camera,
        (
            With<FollowCamera>,
            Without<XrEyeCamera>,
            Without<XrUiCamera>,
        ),
    >,
    mut heads: Query<(&RiderHead, &mut Visibility), Without<XrMenuPanel>>,
    mut images: ResMut<Assets<Image>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let want = xr.state.in_headset() && xr.frame.is_some();
    // The own head is not drawn while the eyes are in it (the helmet's
    // straps and the face from inside): hidden during the session, shown
    // again after.
    let head = if xr.state.in_session() {
        Visibility::Hidden
    } else {
        Visibility::Inherited
    };
    for (h, mut v) in &mut heads {
        if h.local && *v != head {
            *v = head;
        }
    }
    if want && eyes.is_empty() {
        for i in 0..2 {
            commands.spawn((
                Camera3d::default(),
                Camera {
                    order: i as isize,
                    // The first eye clears the canvas, the second draws
                    // beside it (Bevy's split screen).
                    clear_color: if i == 0 {
                        ClearColorConfig::Default
                    } else {
                        ClearColorConfig::None
                    },
                    is_active: false,
                    ..default()
                },
                Projection::custom(EyeProjection::from_tangents(
                    [-1.0, 1.0, -1.0, 1.0],
                    xr::EYE_NEAR_M,
                )),
                Transform::default(),
                ocw_render::world::fog(),
                bevy::light::ShadowFilteringMethod::Gaussian,
                // The world and the VR-only things (the bike computer, the
                // menu's panel, the controllers).
                ocw_render::vr::eye_layers(),
                XrEyeCamera(i),
            ));
        }
        spawn_session_things(&mut commands, &mut images, &mut meshes, &mut materials);
        info!("xr: eye cameras on, the bike computer and the controllers; no flat UI");
    } else if !want && !eyes.is_empty() {
        for e in &eyes {
            commands.entity(e).despawn();
        }
        for (e, _) in &ui_cams {
            commands.entity(e).despawn();
        }
        for (e, _) in &panels {
            commands.entity(e).despawn();
        }
        for e in &controllers {
            commands.entity(e).despawn();
        }
        info!("xr: eye cameras off, the flat view again");
    }
    // The flat UI draws (into the panel's picture) only while the menu is
    // open; the panel shows it then.
    let menu_open = menu.is_some_and(|m| m.open);
    for (_, mut cam) in ui_cams {
        if cam.is_active != menu_open {
            cam.is_active = menu_open;
        }
    }
    let shown = if menu_open {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    };
    for (_, mut v) in panels {
        if *v != shown {
            *v = shown;
        }
    }
    // The chase camera rests while the eyes draw (the session hidden: it
    // stays off, nothing is shown).
    let follow_on = !xr.state.in_session();
    for mut cam in &mut follow {
        if cam.is_active != follow_on {
            cam.is_active = follow_on;
        }
    }
}

/// The warm-up eye ([`XrWarmCamera`]): there while VR is offered (before
/// and between sessions), at the chase camera, drawing one frame every
/// [`WARM_EVERY_S`] (the first at once) and resting in between; gone in a
/// session and where VR is not offered.
#[allow(clippy::type_complexity)] // a Bevy system
fn warm_eye_pipelines(
    mut commands: Commands,
    mut xr: ResMut<WebXr>,
    time: Res<Time>,
    mut images: ResMut<Assets<Image>>,
    follow: Query<&GlobalTransform, (With<FollowCamera>, Without<XrWarmCamera>)>,
    mut warm: Query<
        (Entity, &mut Camera, &mut Transform, &mut GlobalTransform),
        With<XrWarmCamera>,
    >,
    stream: Option<Res<crate::world::WorldStream>>,
) {
    // Anything still to compile or to build puts the count back to 0.
    let pending = (
        ocw_render::switches::pipelines_pending(),
        ocw_render::package::tiles_in_flight(),
    );
    let world_waiting = stream.as_deref().is_some_and(|s| !s.started);
    xr.warm_pending = pending;
    if pending != (0, 0) || world_waiting {
        xr.warm_clear = 0;
    }
    let wanted = matches!(xr.state, XrState::Offered | XrState::Ended);
    let at = follow.iter().next().copied();
    let (Some(at), true) = (at, wanted) else {
        for (e, ..) in &warm {
            commands.entity(e).despawn();
        }
        return;
    };
    if warm.is_empty() {
        let picture = images.add(Image::new_target_texture(
            WARM_PX[0],
            WARM_PX[1],
            TextureFormat::Rgba8UnormSrgb,
            None,
        ));
        commands.spawn((
            Camera3d::default(),
            Camera {
                order: -20,
                is_active: false,
                ..default()
            },
            RenderTarget::Image(picture.into()),
            // The eyes' kind of projection (not their asymmetric frusta).
            Projection::custom(EyeProjection::from_tangents(
                [-1.2, 1.2, -0.7, 0.7],
                xr::EYE_NEAR_M,
            )),
            at.compute_transform(),
            at,
            ocw_render::world::fog(),
            bevy::light::ShadowFilteringMethod::Gaussian,
            ocw_render::vr::eye_layers(),
            XrWarmCamera,
        ));
        return;
    }
    let now = time.elapsed_secs();
    let every = if xr.warm_ready {
        WARM_EVERY_S
    } else {
        WARM_FIRST_EVERY_S
    };
    for (_, mut cam, mut t, mut g) in &mut warm {
        // A quarter turn more at each frame (about the chase camera's
        // vertical axis).
        let mut look = at.compute_transform();
        look.rotate_y(std::f32::consts::FRAC_PI_2 * (xr.warm_frames % WARM_TURN) as f32);
        *t = look;
        *g = GlobalTransform::from(look);
        if cam.is_active {
            cam.is_active = false;
        } else if xr.warm_frames == 0 || now - xr.warm_last_s >= every {
            cam.is_active = true;
            xr.warm_frames += 1;
            xr.warm_last_s = now;
            xr.warm_clear = warm_step(xr.warm_clear, pending.0, pending.1, world_waiting);
            if xr.warm_clear >= WARM_CLEAR_FRAMES && !xr.warm_ready {
                xr.warm_ready = true;
                info!(
                    "xr: the headset view is prepared ({} warm-up frames, {} pipelines compiled)",
                    xr.warm_frames,
                    ocw_render::switches::compiled_total()
                );
            }
        }
    }
}

/// The flat UI's camera (into a picture), the menu's panel showing it, and
/// the two controllers – all on the eyes' layer only.
fn spawn_session_things(
    commands: &mut Commands,
    images: &mut Assets<Image>,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
) {
    let [w, h] = xr::MENU_PANEL_PX;
    let picture = images.add(Image::new_target_texture(
        w,
        h,
        TextureFormat::Rgba8UnormSrgb,
        None,
    ));
    commands.spawn((
        Camera2d,
        Camera {
            order: 20,
            is_active: false,
            clear_color: ClearColorConfig::Custom(Color::srgba(0.02, 0.03, 0.04, 0.92)),
            ..default()
        },
        RenderTarget::Image(picture.clone().into()),
        // Every UI node without its own camera is drawn by this one: the
        // HUD never lands in an eye (14I W2).
        bevy::ui::IsDefaultUiCamera,
        XrUiCamera,
    ));
    let pw = xr::MENU_PANEL_WIDTH_M;
    let ph = pw * h as f32 / w as f32;
    commands.spawn((
        Mesh3d(meshes.add(Rectangle::new(pw, ph))),
        MeshMaterial3d(materials.add(StandardMaterial {
            base_color_texture: Some(picture),
            unlit: true,
            alpha_mode: AlphaMode::Blend,
            ..default()
        })),
        Transform::default(),
        Visibility::Hidden,
        RenderLayers::layer(VR_LAYER),
        bevy::light::NotShadowCaster,
        XrMenuPanel,
        // The laser pointer points at it (14I stage 2).
        ocw_render::vr::pointer::VrPanel::menu(),
    ));
    // A Touch controller, simply: the handle and the tracking ring.
    let body = materials.add(StandardMaterial {
        base_color: Color::srgb(0.09, 0.09, 0.1),
        perceptual_roughness: 0.45,
        ..default()
    });
    let ring = materials.add(StandardMaterial {
        base_color: Color::srgb(0.75, 0.77, 0.8),
        perceptual_roughness: 0.35,
        ..default()
    });
    let handle = meshes.add(Capsule3d::new(0.019, 0.075));
    let torus = meshes.add(Torus::new(0.032, 0.045));
    // Each part a top-level entity placed with its global transform in
    // the eyes' frame (a child would follow one frame late).
    for hand in [xr::Hand::Left, xr::Hand::Right] {
        let side = if hand == xr::Hand::Left { 1.0 } else { -1.0 };
        let parts = [
            // The grip's −Z runs along the handle (WebXR's grip space).
            (
                handle.clone(),
                body.clone(),
                Transform::from_rotation(Quat::from_rotation_x(std::f32::consts::FRAC_PI_2)),
            ),
            (
                torus.clone(),
                ring.clone(),
                Transform::from_xyz(side * 0.012, 0.035, -0.055)
                    .with_rotation(Quat::from_rotation_x(0.6)),
            ),
        ];
        for (mesh, material, offset) in parts {
            commands.spawn((
                Mesh3d(mesh),
                MeshMaterial3d(material),
                Transform::default(),
                Visibility::Hidden,
                RenderLayers::layer(VR_LAYER),
                bevy::light::NotShadowCaster,
                XrController { hand, offset },
            ));
        }
    }
}

/// The rig's targets this frame: the rider's seated eye point in the
/// world, the road's height under the bike and the bike's heading, and the
/// rider's saddle and eye heights above the road (14I Q8).
struct RigTarget {
    eyes: [f32; 3],
    ground_y: f32,
    yaw: f32,
    heights: Option<[f32; 3]>,
}

#[allow(clippy::type_complexity)] // Bevy system queries
fn rig_target(
    avatars: &Query<(&Avatar, &AvatarRig, &GlobalTransform), Without<XrEyeCamera>>,
    follow: &Query<&GlobalTransform, (With<FollowCamera>, Without<XrEyeCamera>)>,
) -> Option<RigTarget> {
    if let Some((_, rig, g)) = avatars.iter().find(|(a, ..)| a.is_local) {
        let (_, r, t) = g.to_scale_rotation_translation();
        let seated = rig.eye_point(0.0);
        let standing = rig.eye_point(1.0);
        // Turned with the bike only (no pitch from the road: the eye point
        // in the bike's frame, the bike's heading).
        let yaw = xr::yaw_of(r.to_array());
        let eyes = t + Quat::from_array(xr::yaw_quat(yaw)) * seated;
        return Some(RigTarget {
            eyes: eyes.to_array(),
            ground_y: t.y,
            yaw,
            heights: Some([rig.saddle_height(), seated.y, standing.y]),
        });
    }
    let g = follow.single().ok()?;
    let (_, r, t) = g.to_scale_rotation_translation();
    Some(RigTarget {
        eyes: t.to_array(),
        ground_y: t.y - xr::SEATED_EYE_M,
        yaw: xr::yaw_of(r.to_array()),
        heights: None,
    })
}

/// The reference space's origin in the world and its heading this frame
/// (the anchor on the rider's eye point, 14I Q8), and the rig's target.
fn rig_origin(xr: &WebXr, target: &RigTarget, frame: &XrFrame) -> ([f32; 3], f32) {
    let anchor = xr.anchor.unwrap_or(Anchor::from_viewer(frame.viewer));
    xr::space_origin(xr.space, anchor, target.eyes, target.ground_y, target.yaw)
}

fn to_transform(p: xr::Pose) -> Transform {
    Transform {
        translation: Vec3::from_array(p.position),
        rotation: Quat::from_array(p.orientation),
        scale: Vec3::ONE,
    }
}

/// Puts each eye where its view is, with its projection, in its part of
/// the canvas (after the transforms: the eyes are top-level entities, so
/// their global transform is written here too); the menu's panel ahead of
/// the rider's eye point.
#[allow(clippy::type_complexity)] // a Bevy system query
fn place_eyes(
    mut xr: ResMut<WebXr>,
    avatars: Query<(&Avatar, &AvatarRig, &GlobalTransform), Without<XrEyeCamera>>,
    follow: Query<&GlobalTransform, (With<FollowCamera>, Without<XrEyeCamera>)>,
    window: Query<&Window, With<PrimaryWindow>>,
    mut eyes: Query<(
        &XrEyeCamera,
        &mut Camera,
        &mut Projection,
        &mut Transform,
        &mut GlobalTransform,
    )>,
    mut panels: Query<
        (&mut Transform, &mut GlobalTransform),
        (
            // The menu's and the log's: one place, never both at once.
            Or<(With<XrMenuPanel>, With<VrLogPanel>)>,
            Without<XrEyeCamera>,
            Without<Avatar>,
            Without<FollowCamera>,
        ),
    >,
) {
    let Some(frame) = xr.frame.clone() else {
        return;
    };
    let Some(target) = rig_target(&avatars, &follow) else {
        return;
    };
    let (origin, yaw) = rig_origin(&xr, &target, &frame);
    if let Some([saddle, seated, standing]) = target.heights {
        xr.saddle_m = Some(saddle);
        xr.eye_seated_m = Some(seated);
        xr.eye_standing_m = Some(standing);
    }
    for (mut t, mut g) in &mut panels {
        *t = to_transform(xr::menu_panel_pose(target.eyes, target.yaw));
        *g = GlobalTransform::from(*t);
    }
    let size = window
        .single()
        .map_or([1, 1], |w| [w.physical_width(), w.physical_height()]);
    let mut placed = Vec::new();
    for (eye, mut cam, mut proj, mut t, mut g) in &mut eyes {
        let view = frame.views.get(eye.0);
        let rect = view.and_then(|v| v.canvas_rect(frame.framebuffer));
        let tangents = view.map(|v| xr::frustum_tangents(&v.projection));
        let (Some(view), Some(rect), Some(Ok(tangents))) = (view, rect, tangents) else {
            // No such view this frame (mono, or no pose): this eye rests.
            if cam.is_active {
                cam.is_active = false;
            }
            continue;
        };
        *t = to_transform(xr::rig_eye(origin, yaw, view.pose));
        *g = GlobalTransform::from(*t);
        let (pos, px) = xr::rect_pixels(rect, size);
        let viewport = Viewport {
            physical_position: UVec2::from_array(pos),
            physical_size: UVec2::from_array(px),
            ..default()
        };
        if cam.viewport.as_ref().is_none_or(|v| {
            v.physical_position != viewport.physical_position
                || v.physical_size != viewport.physical_size
        }) {
            cam.viewport = Some(viewport);
        }
        if !cam.is_active {
            cam.is_active = true;
        }
        if let Projection::Custom(c) = &mut *proj
            && let Some(ep) = c.get_mut::<EyeProjection>()
            && let fov = ocw_render::vr::fov_of_tangents(tangents)
            && ep.fov != fov
        {
            ep.fov = fov;
        }
        placed.push((
            eye.0,
            (t.translation, t.rotation, [pos[0], pos[1], px[0], px[1]]),
        ));
    }
    // In the views' order (the query's order is not).
    placed.sort_by_key(|(i, _)| *i);
    let placed: Vec<_> = placed.into_iter().map(|(_, e)| e).collect();
    if !placed.is_empty() {
        let mid = placed.iter().map(|(p, ..)| *p).sum::<Vec3>() / placed.len() as f32;
        xr.eye_above_road_m = Some(mid.y - target.ground_y);
        xr.eye_from_point_m =
            Some(Vec2::new(mid.x - target.eyes[0], mid.z - target.eyes[2]).length());
        xr.placed += 1;
        xr.eyes = placed;
    }
}

/// The laser pointer's world rays (left, right; 14I stage 2): each hand's
/// aim pose (`targetRaySpace`, in the reference space) through the rig
/// (`origin`, `yaw`: [`rig_origin`]) like the eyes.
pub fn aim_rays(rig: Option<([f32; 3], f32)>, pads: &[XrPad]) -> [Option<ocw_xr::pointer::Ray>; 2] {
    let Some((origin, yaw)) = rig else {
        return [None; 2];
    };
    let mut aims = [None; 2];
    for p in pads {
        let k = match p.hand {
            xr::Hand::Left => 0,
            xr::Hand::Right => 1,
            xr::Hand::None => continue,
        };
        aims[k] = p.aim.map(xr::glam_pose);
    }
    ocw_render::vr::pointer::aim_rays(aims, |a| {
        let p = xr::Pose {
            position: a.position.to_array(),
            orientation: a.orientation.to_array(),
        };
        xr::glam_pose(xr::rig_eye(origin, yaw, p))
    })
}

/// The controllers at their grips (in the rig like the eyes), hidden when
/// not tracked; the laser pointer's rays from their aim poses.
#[allow(clippy::type_complexity)] // a Bevy system query
fn place_controllers(
    xr: Res<WebXr>,
    mut vr: ResMut<VrSession>,
    avatars: Query<(&Avatar, &AvatarRig, &GlobalTransform), Without<XrEyeCamera>>,
    follow: Query<&GlobalTransform, (With<FollowCamera>, Without<XrEyeCamera>)>,
    mut controllers: Query<
        (
            &XrController,
            &mut Transform,
            &mut GlobalTransform,
            &mut Visibility,
        ),
        (Without<XrEyeCamera>, Without<FollowCamera>, Without<Avatar>),
    >,
) {
    let rig = xr
        .frame
        .as_ref()
        .zip(rig_target(&avatars, &follow))
        .map(|(f, target)| rig_origin(&xr, &target, f));
    let rays = if xr.state.in_headset() {
        aim_rays(rig, &xr.pads)
    } else {
        [None; 2]
    };
    if vr.aim != rays {
        vr.aim = rays;
    }
    for (c, mut t, mut gt, mut v) in &mut controllers {
        let grip = xr
            .pads
            .iter()
            .find(|p| p.hand == c.hand)
            .and_then(|p| p.grip);
        let want = match (rig, grip) {
            (Some((origin, yaw)), Some(g)) => {
                *t = to_transform(xr::rig_eye(origin, yaw, g)).mul_transform(c.offset);
                *gt = GlobalTransform::from(*t);
                Visibility::Inherited
            }
            _ => Visibility::Hidden,
        };
        if *v != want {
            *v = want;
        }
    }
}

impl WebXr {
    /// The page's recentre event: whether it recentres. A squeeze does not
    /// with controllers whose grips the app reads: there one grip is the
    /// bike computer's next screen (left; spec 3.2 *VR (H4)*) or the photo
    /// (right), in the menu its tabs, and both held 0.6 s recentre.
    fn page_recentre(&mut self, detail: &str, menu_open: bool) -> bool {
        if detail == "squeeze" && (menu_open || !self.pads.is_empty()) {
            return false;
        }
        self.anchor = None;
        self.recentres += 1;
        true
    }
}

/// `window.ocw.xr()`'s JSON.
#[allow(clippy::type_complexity, clippy::too_many_arguments)] // a Bevy system
fn publish(
    xr: Res<WebXr>,
    vr: Res<VrSession>,
    quality: Option<Res<ocw_ui::quality::QualityChoice>>,
    ui_cams: Query<(&Camera, Option<&RenderTarget>), With<XrUiCamera>>,
    default_ui: Query<Entity, With<bevy::ui::IsDefaultUiCamera>>,
    computer: Query<
        (&GlobalTransform, &InheritedVisibility),
        With<ocw_render::vr::computer::ComputerRoot>,
    >,
    controllers: Query<(&XrController, &InheritedVisibility)>,
    log: Option<Res<VrLog>>,
    pointer: Option<Res<ocw_render::vr::pointer::VrPointer>>,
    screen: Option<Res<ocw_render::vr::computer::ScreenDraws>>,
) {
    let log = log.map(|l| {
        serde_json::json!({
            "open": l.open,
            "shown": l.shown,
            "back": l.back,
            "errors": l.errors,
            "warnings": l.warnings,
            "rows": l.rows.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(),
            "asked": l.asked,
        })
    });
    let r = |v: Option<f32>| v.map(|x| (x * 100.0).round() / 100.0);
    let eyes: Vec<_> = xr
        .eyes
        .iter()
        .map(|(p, q, vp)| {
            let (yaw, pitch, roll) = q.to_euler(EulerRot::YXZ);
            serde_json::json!({
                "pos": [p.x, p.y, p.z],
                "yaw_deg": yaw.to_degrees(),
                "pitch_deg": pitch.to_degrees(),
                "roll_deg": roll.to_degrees(),
                "viewport": vp,
            })
        })
        .collect();
    let s = &xr.stats;
    // No flat UI over the eyes (14I W2): the only default UI camera is
    // ours, drawing into a picture.
    let ui_into_picture = ui_cams
        .iter()
        .all(|(_, t)| matches!(t, Some(RenderTarget::Image(_))));
    let flat_ui =
        !(ui_cams.iter().count() == 1 && default_ui.iter().count() == 1 && ui_into_picture);
    let computer = computer.single().ok().map(|(g, v)| {
        let p = g.translation();
        serde_json::json!({"pos": [p.x, p.y, p.z], "visible": v.get()})
    });
    let controllers_shown = controllers.iter().filter(|(_, v)| v.get()).count();
    let pads: Vec<_> = xr
        .pads
        .iter()
        .map(|p| {
            serde_json::json!({
                "hand": format!("{:?}", p.hand).to_lowercase(),
                "tracked": p.grip.is_some(),
                "aimed": p.aim.is_some(),
                "buttons": p.buttons,
                "stick": [p.axes[2], p.axes[3]],
            })
        })
        .collect();
    let json = serde_json::json!({
        "state": xr.state.name(),
        "in_headset": xr.state.in_headset(),
        "frames": xr.frames,
        "placed": xr.placed,
        "views": xr.frame.as_ref().map_or(0, |f| f.views.len()),
        "framebuffer": xr.frame.as_ref().map(|f| f.framebuffer),
        "viewer": xr.frame.as_ref().map(|f| f.viewer.position),
        "space": xr.space.name(),
        "anchored": xr.anchor.is_some(),
        "recentres": xr.recentres,
        "saddle_m": r(xr.saddle_m),
        "eye_seated_m": r(xr.eye_seated_m),
        "eye_standing_m": r(xr.eye_standing_m),
        "head_m": r(xr.head_m),
        "eye_above_road_m": xr.eye_above_road_m,
        "eye_from_point_m": xr.eye_from_point_m,
        "eyes": eyes,
        "fps": r(s.fps()),
        "gap_ms_p50": r(s.gap_ms(0.5)),
        "gap_ms_p95": r(s.gap_ms(0.95)),
        "work_ms_p50": r(s.work_ms(0.5)),
        "work_ms_p95": r(s.work_ms(0.95)),
        "longest_gap_ms": (s.longest_gap_ms * 100.0).round() / 100.0,
        "late": s.late(),
        "quality": quality.map(|q| serde_json::json!({"level": q.level.name(), "reason": q.reason})),
        "headset": headset_name(headset_of(&xr.user_agent, page_mobile())),
        "warm_frames": xr.warm_frames,
        "pipelines_compiled": ocw_render::switches::compiled_total(),
        "compiled_in_session": xr.compiled_at_start.map(|s| ocw_render::switches::compiled_total().saturating_sub(s)),
        "flat_ui": flat_ui && xr.state.in_headset(),
        "menu_panel": ui_cams.iter().any(|(c, _)| c.is_active),
        "log": log,
        "computer": computer,
        "computer_screen": {
            "shown": vr.shown,
            "link": vr.link,
            "frame": vr.frame,
            "title": screen.as_ref().and_then(|s| s.0.view.as_ref()).map(|v| v.top.title.as_str()),
            "pictures": screen.as_ref().map(|s| s.0.pictures),
            "frames": screen.as_ref().map(|s| s.0.frames),
        },
        "controllers_shown": controllers_shown,
        "pads": pads,
        "pointer": pointer.map(|p| p.line()),
        "error": xr.last_error,
        "failed": xr.failed,
    });
    // The warm-up before VR (14I *The headset level*; added apart: one
    // `json!` this long reaches the macro's recursion limit).
    let mut json = json;
    for (k, v) in [
        ("warm_ready", serde_json::json!(xr.warm_ready)),
        ("warm_clear", serde_json::json!(xr.warm_clear)),
        ("pipelines_pending", serde_json::json!(xr.warm_pending.0)),
        ("tiles_in_flight", serde_json::json!(xr.warm_pending.1)),
    ] {
        json[k] = v;
    }
    *JSON.lock().expect("not poisoned") = json.to_string();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(views: usize) -> Vec<f32> {
        let mut d = vec![xr::FRAME_LAYOUT, views as f32, 200.0, 100.0, 16.0, 5.0];
        d.extend_from_slice(&[0.0, 1.6, 0.0, 0.0, 0.0, 0.0, 1.0]);
        for i in 0..views {
            d.push(i as f32 + 1.0);
            d.extend_from_slice(&[100.0 * i as f32, 0.0, 100.0, 100.0]);
            // glFrustum(-0.1, 0.1, -0.1, 0.1, 0.1, 100)
            let (n, f) = (0.1f32, 100.0f32);
            d.extend_from_slice(&[
                1.0,
                0.0,
                0.0,
                0.0,
                0.0,
                1.0,
                0.0,
                0.0,
                0.0,
                0.0,
                -(f + n) / (f - n),
                -1.0,
                0.0,
                0.0,
                -2.0 * f * n / (f - n),
                0.0,
            ]);
            d.extend_from_slice(&[-0.03 + 0.06 * i as f32, 1.6, 0.0, 0.0, 0.0, 0.0, 1.0]);
        }
        d
    }

    #[test]
    fn the_pages_log_tail_is_read() {
        let t = parse_log_tail(
            r#"{"added":7,"kept":5,"errors":1,"warnings":2,"lines":["+   1.000 E no"]}"#,
        );
        assert_eq!((t.added, t.kept, t.errors, t.warnings), (7, 5, 1, 2));
        assert_eq!(t.lines, ["+   1.000 E no"]);
        // A page without the log: nothing, no panic.
        assert_eq!(parse_log_tail(""), LogTail::default());
    }

    /// Both controllers, the right one's grip tracked at (0.2, 1.1, −0.3)
    /// and its stick pushed forward.
    fn pads() -> Vec<f32> {
        let mut d = vec![xr::PADS_LAYOUT, 2.0];
        d.extend_from_slice(&[1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0]);
        d.extend_from_slice(&[0.0; 11]);
        d.extend_from_slice(&[2.0, 1.0, 0.2, 1.1, -0.3, 0.0, 0.0, 0.0, 1.0]);
        d.extend_from_slice(&[0.0; 7]);
        d.extend_from_slice(&[0.0, 0.0, 0.0, -1.0]);
        d
    }

    fn app() -> App {
        app_of(WebXrPlugin::default())
    }

    fn app_of(plugin: WebXrPlugin) -> App {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            TransformPlugin,
            bevy::input::InputPlugin,
            bevy::asset::AssetPlugin::default(),
        ))
        .init_asset::<Image>()
        .init_asset::<Mesh>()
        .init_asset::<StandardMaterial>()
        .add_plugins(plugin);
        // A 1280 × 720 canvas.
        app.world_mut().spawn((Window::default(), PrimaryWindow));
        app.world_mut().spawn((
            Camera3d::default(),
            Transform::from_xyz(5.0, 3.0, 9.0),
            FollowCamera,
        ));
        app
    }

    fn eyes(app: &mut App) -> Vec<(XrEyeCamera, Camera, GlobalTransform)> {
        let mut q = app
            .world_mut()
            .query::<(&XrEyeCamera, &Camera, &GlobalTransform)>();
        let mut v: Vec<_> = q
            .iter(app.world())
            .map(|(e, c, g)| (*e, c.clone(), *g))
            .collect();
        v.sort_by_key(|(e, ..)| e.0);
        v
    }

    fn follow_active(app: &mut App) -> bool {
        let mut q = app
            .world_mut()
            .query_filtered::<&Camera, With<FollowCamera>>();
        q.single(app.world()).unwrap().is_active
    }

    /// The Quest 3's flat page (page log of 2026-12-26, 462 of 908 draw
    /// calls for shadow maps): once the page offers VR on a standalone
    /// headset no shadow maps are drawn, before Enter VR – the `device`
    /// event comes only with it –; a computer's page with a headset on a
    /// cable keeps them.
    #[test]
    fn the_flat_page_drops_the_shadow_maps_once_a_standalone_headset_is_there() {
        use ocw_render::quality::RenderQuality;
        use ocw_ui::quality::{QualityContext, set_quality};
        let quest = "Mozilla/5.0 (X11; Linux x86_64; Quest 3) AppleWebKit/537.36 \
                     OculusBrowser/35.0 Chrome/128.0 VR Safari/537.36";
        let desktop = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) \
                       Chrome/131.0 Safari/537.36";
        for (ua, shadows) in [(quest, false), (desktop, true)] {
            let mut w = World::new();
            w.insert_resource(QualityContext {
                api: GpuApi::WebGl2,
                ..default()
            });
            w.insert_resource(WebXr {
                user_agent: ua.into(),
                ..default()
            });
            // Low on WebGL 2 (another test reads the page's last setting).
            set_quality(&mut w, QualitySetting::Auto);
            let drawn = |w: &mut World| {
                xr_quality(w);
                w.resource::<RenderQuality>().0.sun_shadows
            };
            assert!(drawn(&mut w), "nobody knows yet whether VR is there");
            w.resource_mut::<WebXr>().state = XrState::Offered;
            assert_eq!(drawn(&mut w), shadows, "{ua}");
        }
    }

    /// The same through the plugin: it knows the headset from the start,
    /// so the frame that hears of VR draws no shadow maps any more. (Not
    /// whole frames: those would take the events of the page's one inbox
    /// from the session's test.)
    #[test]
    fn the_plugin_knows_the_headset_before_enter_vr() {
        use ocw_render::quality::RenderQuality;
        use ocw_ui::quality::{QualityContext, set_quality};
        let mut app = app_of(WebXrPlugin {
            user_agent: || "Mozilla/5.0 (X11; Linux x86_64; Quest 3) OculusBrowser/35.0".into(),
        });
        app.insert_resource(QualityContext {
            api: GpuApi::WebGl2,
            ..default()
        });
        set_quality(app.world_mut(), QualitySetting::Auto);
        let drawn = |app: &App| app.world().resource::<RenderQuality>().0.sun_shadows;
        app.world_mut().run_schedule(Update);
        assert!(drawn(&app), "nobody knows yet whether VR is there");
        app.world_mut().resource_mut::<WebXr>().state = XrState::Offered;
        app.world_mut().run_schedule(Update);
        assert!(!drawn(&app));
    }

    /// Spec 3.2 H4: on the Quest a tap on one grip is the bike computer's
    /// next screen (or the photo), not a recentre as before; both grips
    /// held recentre; without readable controllers a squeeze still does.
    #[test]
    fn one_grip_does_not_recentre_on_the_quest() {
        let mut xr = WebXr::default();
        assert!(xr.page_recentre("squeeze", false), "no controllers");
        assert!(!xr.page_recentre("squeeze", true), "the menu's tabs");
        let hand = |hand, squeeze: f32| XrPad {
            hand,
            grip: None,
            buttons: [0.0, squeeze, 0.0, 0.0, 0.0, 0.0, 0.0],
            axes: [0.0; 4],
            aim: None,
        };
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::input::InputPlugin))
            .insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
                std::time::Duration::from_millis(50),
            ))
            .init_resource::<WebXr>()
            .init_resource::<VrSession>()
            .add_systems(Update, vr_session);
        ocw_render::vr::controllers::plugin(&mut app);
        app.world_mut().resource_mut::<WebXr>().state = XrState::Running;
        let mut squeeze = |left: f32, right: f32, frames: usize| {
            for _ in 0..frames {
                let mut xr = app.world_mut().resource_mut::<WebXr>();
                xr.pads = vec![hand(xr::Hand::Left, left), hand(xr::Hand::Right, right)];
                app.update();
            }
            let mut xr = app.world_mut().resource_mut::<WebXr>();
            assert!(!xr.page_recentre("squeeze", false), "controllers");
            xr.recentres
        };
        assert_eq!(squeeze(1.0, 0.0, 4), 0, "the left grip alone");
        assert_eq!(squeeze(0.0, 0.0, 2), 0);
        assert_eq!(squeeze(1.0, 1.0, 16), 1, "both, 0.8 s");
        let mut xr = app.world_mut().resource_mut::<WebXr>();
        assert!(xr.page_recentre("reset", false), "the headset's own");
    }

    /// Spec 14I (decided 2026-12-20; regression: on the Quest the Change
    /// world globe could not be turned or zoomed): with the start-point
    /// globe open in the headset, the Quest's right stick turns it, the
    /// right trigger zooms in and the left out, A picks at the crosshair –
    /// through the WebXR glue (the page's pads → `PadReader` → the VR
    /// session → the globe's pad seam), not the pure core – and none of it
    /// reaches the controllers' gamepad, so the ride does not steer.
    #[test]
    fn the_globe_turns_zooms_and_picks_from_quest_pads() {
        use ocw_ui::globe::{GlobePurpose, GlobeView};
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::input::InputPlugin))
            .insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
                std::time::Duration::from_millis(50),
            ))
            .init_resource::<WebXr>()
            .init_resource::<VrSession>()
            .insert_resource(MenuView {
                open: true,
                ..default()
            })
            .add_systems(Update, vr_session);
        ocw_render::vr::controllers::plugin(&mut app);
        ocw_ui::globe::input_plugin(&mut app);
        app.world_mut().spawn((Window::default(), PrimaryWindow));
        {
            let mut v = app.world_mut().resource_mut::<GlobeView>();
            v.shown = true;
            v.rect = Some([0.0, 0.0, 853.0, 720.0]);
            v.purpose = GlobePurpose::StartPoint;
            let c = v.globe.take_over();
            c.lat = 47.0;
            c.lon = 8.0;
            c.altitude_km = 3000.0;
        }
        app.world_mut().resource_mut::<WebXr>().state = XrState::Running;
        // `oculus-touch-v2`: buttons (trigger, squeeze, –, stick press,
        // X / A, Y / B, thumbrest), axes (–, –, x, y; WebXR's y + toward
        // the rider).
        let quest = |app: &mut App, left: [f32; 7], right: [f32; 7], right_axes: [f32; 4]| {
            let mut d = vec![xr::PADS_LAYOUT, 2.0];
            d.extend_from_slice(&[1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0]);
            d.extend_from_slice(&left);
            d.extend_from_slice(&[0.0; 4]);
            d.extend_from_slice(&[2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0]);
            d.extend_from_slice(&right);
            d.extend_from_slice(&right_axes);
            app.world_mut().resource_mut::<WebXr>().pads = xr::parse_pads(&d).unwrap();
            app.update();
        };
        let cam = |app: &App| app.world().resource::<GlobeView>().globe.camera;
        for _ in 0..3 {
            quest(&mut app, [0.0; 7], [0.0; 7], [0.0; 4]);
        }
        assert!(app.world().resource::<GlobeView>().stick);
        assert!(app.world().resource::<VrSession>().globe_open);
        assert!(
            app.world()
                .resource::<VrSession>()
                .page_hint
                .contains("R stick: turn")
        );
        let before = cam(&app);
        // The right stick to the right: the globe spins.
        for _ in 0..10 {
            quest(&mut app, [0.0; 7], [0.0; 7], [0.0, 0.0, 1.0, 0.0]);
        }
        let turned = cam(&app);
        assert!(
            (turned.lon - before.lon).abs() > 0.5,
            "{before:?} {turned:?}"
        );
        // … and the ride's stick (the gamepad's left stick) rests.
        let mut pads = app
            .world_mut()
            .query_filtered::<&Gamepad, With<ocw_render::vr::controllers::VrPad>>();
        let steer = pads
            .single(app.world())
            .unwrap()
            .get(GamepadAxis::LeftStickX)
            .unwrap_or(0.0);
        assert_eq!(steer, 0.0, "no steering while the globe is open");
        // The right trigger zooms in, the left one out.
        let at = cam(&app).altitude_km;
        for _ in 0..10 {
            quest(
                &mut app,
                [0.0; 7],
                [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
                [0.0; 4],
            );
        }
        let closer = cam(&app).altitude_km;
        assert!(closer < at * 0.8, "{at} → {closer}");
        for _ in 0..10 {
            quest(
                &mut app,
                [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
                [0.0; 7],
                [0.0; 4],
            );
        }
        assert!(cam(&app).altitude_km > closer * 1.2);
        // A picks a start at the crosshair (once per press).
        quest(
            &mut app,
            [0.0; 7],
            [0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            [0.0; 4],
        );
        quest(
            &mut app,
            [0.0; 7],
            [0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            [0.0; 4],
        );
        quest(&mut app, [0.0; 7], [0.0; 7], [0.0; 4]);
        let v = app.world().resource::<GlobeView>();
        assert_eq!(v.picks.len(), 1, "{:?}", v.picks);
        assert!(v.pad_pointer, "the crosshair shows");
        // The menu closed: the globe lets go, the right stick rides again.
        app.world_mut().resource_mut::<MenuView>().open = false;
        for _ in 0..3 {
            quest(&mut app, [0.0; 7], [0.0; 7], [0.0, 0.0, 1.0, 0.0]);
        }
        assert!(!app.world().resource::<VrSession>().globe_open);
        assert!(app.world().resource::<VrSession>().page_hint.is_empty());
        let steer = pads
            .single(app.world())
            .unwrap()
            .get(GamepadAxis::LeftStickX)
            .unwrap_or(0.0);
        assert!(steer > 0.8, "{steer}");
    }

    /// Spec 14I stage 2 through the WebXR glue: the page's pads with the
    /// right hand's aim pose (`targetRaySpace`) → `PadReader` → the VR
    /// session; the aim through the rig ([`aim_rays`], as
    /// `place_controllers` does) → the shared laser pointer on the menu's
    /// panel → the globe. The dot on the globe: the right stick's y zooms,
    /// the trigger held while the dot moves turns it, a short pull picks
    /// the point under the dot; the ride's stick rests.
    #[test]
    fn the_quest_laser_turns_and_picks_on_the_globe() {
        use ocw_render::vr::pointer::{VrPanel, VrPointer, VrPointerGlobe};
        use ocw_ui::globe::{GlobePurpose, GlobeView};
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::input::InputPlugin))
            .insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
                std::time::Duration::from_millis(50),
            ))
            .init_resource::<WebXr>()
            .init_resource::<VrSession>()
            .init_resource::<ocw_render::menu::MenuPointer>()
            .insert_resource(MenuView {
                open: true,
                ..default()
            })
            .add_systems(Update, vr_session);
        ocw_render::vr::controllers::plugin(&mut app);
        ocw_render::vr::pointer::plugin(&mut app);
        ocw_ui::globe::input_plugin(&mut app);
        app.world_mut().spawn((Window::default(), PrimaryWindow));
        {
            let mut v = app.world_mut().resource_mut::<GlobeView>();
            v.shown = true;
            v.rect = Some([0.0, 0.0, 853.0, 720.0]);
            v.purpose = GlobePurpose::StartPoint;
            let c = v.globe.take_over();
            c.lat = 47.0;
            c.lon = 8.0;
            c.altitude_km = 3000.0;
        }
        app.world_mut().resource_mut::<WebXr>().state = XrState::Running;
        // The rig: the reference space's origin at (3, 0, 5), turned a
        // quarter left; the panel ahead of the eye point there.
        let (origin, yaw) = ([3.0, 0.0, 5.0], std::f32::consts::FRAC_PI_2);
        let eyes = Vec3::new(3.0, 1.5, 5.0);
        let panel = ocw_xr::pointer::menu_panel_pose(eyes, yaw);
        let t = Transform::from_translation(panel.position).with_rotation(panel.orientation);
        app.world_mut().spawn((
            VrPanel::menu(),
            t,
            GlobalTransform::from(t),
            Visibility::Visible,
        ));
        app.world_mut().spawn((
            VrPointerGlobe,
            ComputedNode {
                size: Vec2::new(853.0, 720.0),
                ..default()
            },
            bevy::ui::UiGlobalTransform::from(bevy::math::Affine2::from_translation(Vec2::new(
                426.5, 360.0,
            ))),
        ));
        // The right hand 0.2 m right of and 0.5 m below the eyes (in the
        // reference space: the rig turns it), aiming at the panel's px.
        let quest = |app: &mut App, at: [f32; 2], trigger: f32, stick_y: f32| {
            let p = VrPanel::menu();
            let to = panel.transform_point(Vec3::new(
                (at[0] / p.px.x - 0.5) * p.size_m.x,
                (0.5 - at[1] / p.px.y) * p.size_m.y,
                0.0,
            ));
            let turn = Quat::from_rotation_y(yaw);
            let hand_ref = Vec3::new(0.2, 1.0, -0.3);
            let hand = Vec3::from_array(origin) + turn * hand_ref;
            let q_world = Quat::from_rotation_arc(Vec3::NEG_Z, (to - hand).normalize());
            let q_ref = turn.inverse() * q_world;
            let mut d = vec![xr::PADS_LAYOUT_AIM, 2.0];
            d.extend_from_slice(&[1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0]);
            d.extend_from_slice(&[0.0; 11]);
            d.extend_from_slice(&[0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0]);
            d.extend_from_slice(&[2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0]);
            d.extend_from_slice(&[trigger, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
            // WebXR's stick y is + toward the rider: up is −.
            d.extend_from_slice(&[0.0, 0.0, 0.0, -stick_y]);
            d.push(1.0);
            d.extend_from_slice(&hand_ref.to_array());
            d.extend_from_slice(&q_ref.to_array());
            let pads = xr::parse_pads(&d).unwrap();
            let rays = aim_rays(Some((origin, yaw)), &pads);
            let mut x = app.world_mut().resource_mut::<WebXr>();
            x.pads = pads;
            drop(x);
            app.world_mut().resource_mut::<VrSession>().aim = rays;
            app.update();
        };
        let cam = |app: &App| app.world().resource::<GlobeView>().globe.camera;
        for _ in 0..3 {
            quest(&mut app, [426.0, 360.0], 0.0, 0.0);
        }
        let ptr = app.world().resource::<VrPointer>();
        assert!(ptr.globe.is_some(), "{}", ptr.line());
        let at = cam(&app).altitude_km;
        for _ in 0..10 {
            quest(&mut app, [426.0, 360.0], 0.0, 0.9);
        }
        assert!(cam(&app).altitude_km < at * 0.8);
        let before = cam(&app);
        quest(&mut app, [426.0, 360.0], 1.0, 0.0);
        for k in 1..=10 {
            quest(&mut app, [426.0, 360.0 - 12.0 * k as f32], 1.0, 0.0);
        }
        quest(&mut app, [426.0, 240.0], 0.0, 0.0);
        quest(&mut app, [426.0, 240.0], 0.0, 0.0);
        let turned = cam(&app);
        assert!(
            (turned.lat - before.lat).abs() > 0.2,
            "{before:?} → {turned:?}"
        );
        let vp = ocw_client::globe::Viewport::new(853.0, 720.0);
        let want = cam(&app).pick(vp, 600.0, 420.0).expect("on the Earth");
        quest(&mut app, [600.0, 420.0], 0.0, 0.0);
        quest(&mut app, [600.0, 420.0], 1.0, 0.0);
        quest(&mut app, [600.0, 420.0], 0.0, 0.0);
        quest(&mut app, [600.0, 420.0], 0.0, 0.0);
        let v = app.world().resource::<GlobeView>();
        assert_eq!(v.picks.len(), 1, "{:?}", v.picks);
        assert!((v.picks[0].0 - want.0).abs() < 1e-3 && (v.picks[0].1 - want.1).abs() < 1e-3);
        let mut pads = app
            .world_mut()
            .query_filtered::<&Gamepad, With<ocw_render::vr::controllers::VrPad>>();
        let steer = pads
            .single(app.world())
            .unwrap()
            .get(GamepadAxis::LeftStickX)
            .unwrap_or(0.0);
        assert_eq!(steer, 0.0, "no steering while the globe is open");
    }

    /// The page's session in the app: entering spawns the eyes at the
    /// views (the chase camera resting), ending brings the flat view back.
    /// One test: the page's inbox is one static, shared by the tests.
    #[test]
    fn a_session_puts_two_eyes_at_the_views_and_ending_removes_them() {
        let mut app = app();
        page_event("supported", "true");
        app.update();
        assert_eq!(app.world().resource::<WebXr>().state, XrState::Offered);
        // VR offered: the warm-up eye is there and draws a frame at once
        // (an eye's projection, into its own picture), then rests.
        app.update();
        let warm = |app: &mut App| {
            let mut q = app
                .world_mut()
                .query_filtered::<(&Camera, &Projection, &RenderTarget), With<XrWarmCamera>>();
            q.iter(app.world())
                .map(|(c, p, t)| {
                    (
                        c.is_active,
                        matches!(p, Projection::Custom(_)),
                        matches!(t, RenderTarget::Image(_)),
                    )
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(warm(&mut app), [(true, true, true)]);
        assert_eq!(app.world().resource::<WebXr>().warm_frames, 1);
        app.update();
        assert_eq!(warm(&mut app), [(false, true, true)], "it rests");
        // A HUD root of the flat UI and the bike computer's (a camera of
        // its own): in the session the HUD is put away (no layout for
        // nobody, 14I *The headset level*), the computer stays.
        let hud = app
            .world_mut()
            .spawn(Node {
                display: Display::Grid,
                ..default()
            })
            .id();
        let own_cam = app.world_mut().spawn_empty().id();
        let panel = app
            .world_mut()
            .spawn((Node::default(), bevy::ui::UiTargetCamera(own_cam)))
            .id();
        let display = |app: &App, e: Entity| app.world().get::<Node>(e).unwrap().display;
        page_event(
            "device",
            "Mozilla/5.0 (X11; Linux x86_64; Quest) AppleWebKit/537.36 OculusBrowser/27.1 Chrome/114.0 VR Safari/537.36",
        );
        page_event("enter", "");
        page_event("started", "");
        page_pads(&pads());
        page_frame(&frame(2));
        // Spawned in one update, placed (with commands applied) in the next.
        app.update();
        page_pads(&pads());
        page_frame(&frame(2));
        app.update();
        let xr = app.world().resource::<WebXr>();
        assert_eq!(xr.state, XrState::Running);
        assert_eq!(xr.frames, 2);
        assert!(xr.placed >= 1);
        assert_eq!(xr.pads.len(), 2);
        // `window.ocw.xr()`'s eyes in the views' order (left first).
        let viewports: Vec<u32> = xr.eyes.iter().map(|(.., vp)| vp[0]).collect();
        assert_eq!(viewports, [0, 640]);
        let e = eyes(&mut app);
        assert_eq!(e.len(), 2);
        assert!(!follow_active(&mut app));
        // No rider: the chase camera is the eye point, the floor
        // SEATED_EYE_M below it (local-floor); the head 1.6 m above the
        // floor, the eyes 6 cm apart around the camera's place.
        let (l, r) = (e[0].2.translation(), e[1].2.translation());
        assert!((l.y - (3.0 - xr::SEATED_EYE_M + 1.6)).abs() < 1e-4, "{l}");
        assert!(
            ((l + r) * 0.5).abs_diff_eq(Vec3::new(5.0, l.y, 9.0), 1e-4),
            "{l} {r}"
        );
        assert!(((r - l).length() - 0.06).abs() < 1e-4, "{l} {r}");
        // Side by side in the 1280 × 720 window (the frame's framebuffer
        // is 200 × 100 with two 100 px views).
        let vp = |c: &Camera| c.viewport.clone().unwrap();
        assert_eq!(vp(&e[0].1).physical_position, UVec2::new(0, 0));
        assert_eq!(vp(&e[0].1).physical_size, UVec2::new(640, 720));
        assert_eq!(vp(&e[1].1).physical_position, UVec2::new(640, 0));
        assert!(e.iter().all(|(_, c, _)| c.is_active));
        let mut wq = app
            .world_mut()
            .query_filtered::<Entity, With<XrWarmCamera>>();
        assert_eq!(
            wq.iter(app.world()).count(),
            0,
            "no warm-up eye in the session"
        );
        assert!(matches!(e[1].1.clear_color, ClearColorConfig::None));
        // W2: the eyes see the bike computer's layer, the chase camera not.
        let mut layers = app
            .world_mut()
            .query_filtered::<&RenderLayers, With<XrEyeCamera>>();
        assert!(
            layers
                .iter(app.world())
                .all(|l| l.intersects(&RenderLayers::layer(VR_LAYER)))
        );
        // W2: no flat UI in the eyes – the default UI camera is ours, it
        // draws into a picture, and rests while the menu is closed.
        let mut ui = app.world_mut().query_filtered::<(&Camera, &RenderTarget), (
            With<XrUiCamera>,
            With<bevy::ui::IsDefaultUiCamera>,
        )>();
        let ui: Vec<_> = ui.iter(app.world()).collect();
        assert_eq!(ui.len(), 1);
        assert!(matches!(ui[0].1, RenderTarget::Image(_)));
        assert!(!ui[0].0.is_active);
        assert!(page_json().contains("\"flat_ui\":false"), "{}", page_json());
        assert_eq!(display(&app, hud), Display::None, "the HUD put away");
        assert_eq!(display(&app, panel), Display::Flex, "the computer stays");
        // The menu open: the UI draws into the panel, which is shown – the
        // HUD as it was.
        app.insert_resource(MenuView {
            open: true,
            ..default()
        });
        page_frame(&frame(2));
        app.update();
        assert!(
            page_json().contains("\"menu_panel\":true"),
            "{}",
            page_json()
        );
        assert_eq!(display(&app, hud), Display::Grid);
        app.insert_resource(MenuView::default());
        page_frame(&frame(2));
        app.update();
        assert_eq!(display(&app, hud), Display::None);
        // The right controller is drawn at its grip (in the rig like the
        // eyes: its grip 0.2 m right of and 0.5 m below the head).
        let mut parts = app
            .world_mut()
            .query::<(&XrController, &GlobalTransform, &Visibility)>();
        let right: Vec<_> = parts
            .iter(app.world())
            .filter(|(c, ..)| c.hand == xr::Hand::Right)
            .map(|(_, g, v)| (g.translation(), *v))
            .collect();
        assert_eq!(right.len(), 2);
        assert!(right.iter().all(|(_, v)| *v == Visibility::Inherited));
        let head = (l + r) * 0.5;
        assert!(
            right
                .iter()
                .any(|(p, _)| (p.y - (head.y - 0.5)).abs() < 0.08),
            "{right:?} head {head}"
        );
        // The controllers reach the renderer's VR session, the stick
        // forward is "faster" on the riding stick.
        let vr = app.world().resource::<VrSession>();
        let c = vr.controllers.expect("controllers");
        assert_eq!(c.stick(ocw_xr::controllers::Input::RightStick), [0.0, 1.0]);
        assert!(vr.shown && vr.exits_on_left_stick);
        assert_eq!(vr.controls_hint, xr::CONTROLS_HINT);
        // W3: the Quest 1's user agent names the headset.
        assert!(
            page_json().contains("\"headset\":\"quest1\""),
            "{}",
            page_json()
        );
        page_event("ended", "");
        app.update();
        app.update();
        assert!(eyes(&mut app).is_empty());
        assert!(follow_active(&mut app));
        let mut ui = app.world_mut().query_filtered::<Entity, With<XrUiCamera>>();
        assert_eq!(
            ui.iter(app.world()).count(),
            0,
            "the flat UI back on screen"
        );
        assert_eq!(display(&app, hud), Display::Grid, "the HUD as before");
        assert!(app.world().get::<XrParkedUi>(hud).is_none());
        assert!(
            page_json().contains("\"state\":\"ended\""),
            "{}",
            page_json()
        );

        // The Quest 3's canvas (2026-12-09: "the canvas at 2.62 px per CSS
        // px", then 6.89, then 8.00, and the canvas never grew): a second
        // session with the headset's 3360 × 1760 framebuffer, the page's
        // window systems on. The canvas takes the framebuffer's pixels at
        // once and keeps them and one scale frame after frame; after the
        // session the page's 1280 × 720 come back.
        app.add_systems(PostUpdate, crate::cap_pixel_ratio);
        // Bevy's default: an unfocused window updates on a timer, outside
        // the XR frames (the emulator's black sessions after a reload).
        app.insert_resource(bevy::winit::WinitSettings::game());
        let quest3 = {
            let mut f = frame(2);
            f[2] = 3360.0;
            f[3] = 1760.0;
            f
        };
        page_event("supported", "true");
        page_event("enter", "");
        page_event("started", "local-floor");
        let mut seen = Vec::new();
        for _ in 0..6 {
            page_frame(&quest3);
            app.update();
            let mut w = app
                .world_mut()
                .query_filtered::<&Window, With<PrimaryWindow>>();
            let w = w.single(app.world()).unwrap();
            seen.push((
                w.resolution.physical_size(),
                w.resolution.scale_factor_override(),
            ));
        }
        assert!(
            seen.iter()
                .all(|s| *s == (UVec2::new(3360, 1760), Some(2.625))),
            "{seen:?}"
        );
        use bevy::winit::{UpdateMode, WinitSettings};
        let modes = |app: &App| {
            let s = app.world().resource::<WinitSettings>();
            (s.focused_mode, s.unfocused_mode)
        };
        assert_eq!(
            modes(&app),
            (UpdateMode::Continuous, UpdateMode::Continuous),
            "every XR frame, focused or not"
        );
        page_event("ended", "");
        app.update();
        app.update();
        let game = WinitSettings::game();
        assert_eq!(modes(&app), (game.focused_mode, game.unfocused_mode));
        let mut w = app
            .world_mut()
            .query_filtered::<&Window, With<PrimaryWindow>>();
        let w = w.single(app.world()).unwrap();
        assert_eq!(w.resolution.physical_size(), UVec2::new(1280, 720));
        assert_eq!(w.resolution.scale_factor_override(), None);
    }

    /// W3: the page's layer options before the session: a Quest 1 with
    /// `auto` gets the `quest1` level's render scale and foveation (the
    /// Quest 1's standalone scale), another headset the browser's own.
    #[test]
    fn the_quest_1_gets_the_quest1_layer() {
        let quest1 = "Mozilla/5.0 (X11; Linux x86_64; Quest 1) AppleWebKit/537.36 OculusBrowser/33.0 Chrome/126.0 VR Safari/537.36";
        let v: serde_json::Value = serde_json::from_str(&page_layer(quest1)).unwrap();
        assert_eq!(v["level"], "quest1");
        assert_eq!(v["headset"], "quest1");
        assert!((v["scale"].as_f64().unwrap() - 0.8).abs() < 1e-6);
        assert_eq!(v["foveation"], 1.0);
        assert_eq!(
            ocw_client::quality::QUEST1_RENDER_SCALE,
            ocw_xr::headset::QUEST_1.render_scale_standalone
        );
        assert_eq!(v["frame_rate"], 72.0);
        // A PC headset in a desktop browser: the browser's own layer.
        let pc = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/131.0 Safari/537.36";
        let v: serde_json::Value = serde_json::from_str(&page_layer(pc)).unwrap();
        assert_eq!(v["level"], "low");
        assert_eq!(v["scale"], 1.0);
        assert!(v["foveation"].is_null());
        assert!(v["frame_rate"].is_null());
        assert_eq!(headset_of(quest1, false), XrHeadset::Quest1);
        assert_eq!(headset_of(pc, false), XrHeadset::Other);
        assert_eq!(headset_of(pc, true), XrHeadset::Standalone);
    }

    /// Enter VR waits for the warm-up (14I *The headset level*): a full
    /// turn of the warm-up eye with nothing to compile or build and the
    /// world there; anything left starts the count again.
    #[test]
    fn the_headset_view_is_ready_after_a_clear_turn() {
        let mut c = 0;
        for _ in 0..WARM_CLEAR_FRAMES {
            assert!(c < WARM_CLEAR_FRAMES);
            c = warm_step(c, 0, 0, false);
        }
        assert_eq!(c, WARM_CLEAR_FRAMES);
        assert_eq!(warm_step(3, 1, 0, false), 0, "a pipeline left");
        assert_eq!(warm_step(3, 0, 2, false), 0, "tiles being built");
        assert_eq!(warm_step(3, 0, 0, true), 0, "the world not there yet");
        assert_eq!(WARM_CLEAR_FRAMES, WARM_TURN, "one full turn");
        // The flat UI: away in a session with the menu closed only.
        assert!(flat_ui_parked(true, false));
        assert!(!flat_ui_parked(true, true));
        assert!(!flat_ui_parked(false, false));
    }

    /// The Quest 3 of 2026-12-09 (OculusBrowser 157: about 5 fps on Low):
    /// `auto` gives it the `standalone` level – a smaller layer, the highest
    /// foveation, 72 Hz.
    #[test]
    fn the_quest_3_gets_the_standalone_layer() {
        let quest3 = "Mozilla/5.0 (X11; Linux x86_64; Quest 3) AppleWebKit/537.36 (KHTML, like Gecko) OculusBrowser/157.0.0.0 Chrome/140.0.0.0 VR Safari/537.36";
        let v: serde_json::Value = serde_json::from_str(&page_layer(quest3)).unwrap();
        assert_eq!(v["level"], "headset", "{v}");
        assert_eq!(v["headset"], "standalone");
        assert!((v["scale"].as_f64().unwrap() - 0.6).abs() < 1e-6);
        assert_eq!(v["foveation"], 1.0);
        assert_eq!(v["frame_rate"], 72.0);
        assert_eq!(headset_of(quest3, false), XrHeadset::Standalone);
    }
}
