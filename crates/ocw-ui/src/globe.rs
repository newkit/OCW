//! The region picker's globe in both apps (spec 4.7.4 *Region downloads*,
//! milestone R-3; Q2 (a): our own globe, drawn by the game, offline).
//!
//! The Earth is drawn by its own camera into an image that a UI node
//! shows (by default the window's left two thirds, the page's place for
//! it; the region page sets [`GlobeView::rect`]): the sphere with the land
//! from Natural Earth's polygons (a 2048 × 1024 mask, lit from the
//! viewer), the coasts and the land borders, the **built worlds' tiles**
//! in a light colour (everything else dimmed), the **outlines of the
//! areas the dropdowns show** with their names where they fit, the
//! **selection** filled with a bright border (a ready-made region the
//! same way, Q10 (a)), and the **cached state** of each area: downloaded
//! solid, partly cached hatched, being downloaded hatched with the share
//! filled from the south, an update available as a dot.
//!
//! **Input** (pointer inside the globe; keys and pad while
//! [`GlobeView::keys`]): drag (mouse, one finger) turns, the wheel, a
//! pinch, + / − (PgUp / PgDn) and the triggers zoom, the arrows and the
//! left stick turn; a click or a tap picks the deepest area shown at
//! that zoom (`ocw_client::globe::view`), A or Enter picks at the
//! crosshair in the middle. A pick sets [`RegionSelect`]; a dropdown's
//! choice there (with its frame request) flies the camera to frame it.
//!
//! Nothing of it exists while the globe is hidden (camera, image, meshes:
//! about 13 MB on the GPU while shown, measured by `globe info`).
//! Console: `globe show | hide | goto | frame | select | pick | cached |
//! zoom | turn | tour | info`.
//!
//! The near 3D view of 4.7.4 (L1 / L2 far-view tiles close up):
//! [`crate::globe_near`], below 400 km when the world has a pyramid.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use bevy::asset::RenderAssetUsages;
use bevy::camera::visibility::RenderLayers;
use bevy::camera::{ClearColorConfig, RenderTarget};
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::image::{ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
use bevy::input::mouse::{AccumulatedMouseScroll, MouseScrollUnit};
use bevy::input::touch::Touches;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::text::FontSize;
use bevy::window::PrimaryWindow;
use ocw_client::globe::mesh::{self, MeshData};
use ocw_client::globe::names;
use ocw_client::globe::natural_earth::{self, is_cut_edge};
use ocw_client::globe::view::{self, Pick};
use ocw_client::globe::{
    Gesture, Globe, GlobeCamera, KEY_ZOOM_PER_S, Viewport, WHEEL_ZOOM, pinch_zoom,
};
use ocw_client::region_selection::{CachedState, Selectable};
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, ConsoleState, Permission};
use ocw_world::area_index::{AreaIndex, Polygon};

use crate::region_select::{RegionIndex, RegionSelect};

/// The render layer of the globe's scene.
pub const GLOBE_LAYER: usize = 15;
/// The globe's UI node: above the menu's veil (100).
pub const GLOBE_Z: i32 = 101;
/// The camera's order (before the ride's camera; it draws into an image).
const CAMERA_ORDER: isize = -35;
/// The land mask's size.
const LAND_W: u32 = 2048;
const LAND_H: u32 = 1024;
/// The sphere's grid (≤ 0.7 km below the true sphere between vertices).
const STACKS: u32 = 128;
const SECTORS: u32 = 256;
/// Heights of the layers above the sphere (km), lowest first.
const LIFT_TILES: f64 = 0.15;
const LIFT_LINES: f64 = 0.25;
const LIFT_CACHED: f64 = 0.35;
const LIFT_SELECTED: f64 = 0.45;
const LIFT_OUTLINES: f64 = 0.55;
const LIFT_RIBBON: f64 = 0.65;
const LIFT_DOT: f64 = 0.75;
/// The longest edge of a filled area's triangles (31 m below the
/// sphere at the middle: under every lift).
const FILL_EDGE_KM: f64 = 40.0;
/// Labels kept ready.
const LABELS: usize = 24;
/// The width of a label's character (logical px) for the fit.
const CHAR_PX: f64 = 8.0;
/// The place and road names' text height at size 1 (% of the window).
const NAME_VH: f32 = 1.6;
/// A character of a name at size 1 per window height (logical px).
const NAME_CHAR_PER_H: f64 = NAME_VH as f64 / 100.0 * 0.58;
/// A place name's colour by rank; a road name's.
const NAME_PLACE: [Color; 4] = [
    Color::srgb(1.0, 1.0, 1.0),
    Color::srgb(0.97, 0.97, 0.97),
    Color::srgb(0.90, 0.90, 0.90),
    Color::srgb(0.82, 0.82, 0.82),
];
const NAME_ROAD: Color = Color::srgb(1.0, 0.93, 0.62);

const OCEAN: [u8; 3] = [16, 33, 58];
const LAND: [u8; 3] = [64, 72, 62];
const SPACE: Color = Color::srgb(0.015, 0.02, 0.035);
const COAST: Color = Color::srgb(0.48, 0.60, 0.72);
const BORDER: Color = Color::srgb(0.62, 0.60, 0.56);
const BUILT: Color = Color::srgb(0.96, 0.89, 0.64);
const OUTLINE: Color = Color::srgb(0.95, 0.95, 0.95);
const SELECTED_FILL: Color = Color::srgba(1.0, 0.70, 0.15, 0.38);
const SELECTED_EDGE: Color = Color::srgb(1.0, 0.80, 0.25);
/// A partly built selection (4.7.4 Q9 (a)): the built part highlighted,
/// the rest of the area grey.
const SELECTED_BUILT: Color = Color::srgb(1.0, 0.66, 0.12);
const SELECTED_REST: Color = Color::srgba(0.62, 0.62, 0.62, 0.55);
const CACHED_FILL: Color = Color::srgb(0.30, 0.78, 0.45);
const UPDATE_DOT: Color = Color::srgb(0.30, 0.62, 1.0);
/// The server's worlds on the start-point globe: filled lightly, outlined.
const WORLD_FILL: Color = Color::srgba(0.25, 0.85, 0.95, 0.22);
const WORLD_EDGE: Color = Color::srgb(0.35, 0.90, 1.0);
/// Roads near the camera.
const ROAD: Color = Color::srgb(0.98, 0.98, 0.92);
/// The start pin: built (a ride can start), not built.
const PIN_BUILT: Color = Color::srgb(0.20, 0.85, 0.35);
const PIN_NOT_BUILT: Color = Color::srgb(0.90, 0.25, 0.20);
const PIN_EDGE: Color = Color::WHITE;
/// The chosen route, in the navigation's magenta, and half its width (px).
const ROUTE: Color = Color::srgb(1.0, 0.25, 0.85);
const ROUTE_HALF_PX: f64 = 2.5;
/// Where on the road the ride starts.
const ROAD_DOT: Color = Color::srgb(1.0, 0.85, 0.2);
/// The lift of the server's worlds' areas and of flat roads (km).
const LIFT_WORLDS: f64 = 0.5;
const LIFT_ROADS: f64 = 0.02;

/// What a pick on the globe does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GlobePurpose {
    /// World → Regions: picks an area (the dropdowns follow).
    #[default]
    Regions,
    /// World → Change world: picks a ride's start point (spec 3.2.1
    /// *Start point on the globe*): the point goes to [`GlobeView::picks`]
    /// and the server's worlds are drawn from [`GlobeMarks`].
    StartPoint,
    /// Where to ride → Download for offline (spec 4.7.5 O1 (b)): a drag
    /// draws a rectangle ([`GlobeView::area_rects`], while
    /// [`GlobeView::area_draws`]), a click or tap toggles the block there
    /// ([`GlobeView::picks`]); the selected blocks are drawn from
    /// [`GlobeMarks::blocks`] (`crate::offline_area`).
    Area,
}

/// What the start-point globe draws besides the Earth (written by
/// `crate::start_pick`): the server's worlds' built areas, the roads near
/// the camera when the app has them, the picked point and the road point
/// the ride starts on.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct GlobeMarks {
    /// Built areas as (lat, lon) rings.
    pub areas: Vec<Vec<[f64; 2]>>,
    /// Roads near the camera: (lat, lon, height m) polylines.
    pub roads: Vec<Vec<[f64; 3]>>,
    /// The roads of the worlds not ridden now (spec 3.2.1, written by
    /// `crate::globe_roads`): the name index's lines by zoom and, close
    /// in, all roads of the graph blocks under the view; (lat, lon,
    /// height m) polylines, the height NaN where not known (laid on the
    /// near view's relief). Drawn like `roads`, under the labels.
    pub far_roads: Vec<Vec<[f64; 3]>>,
    /// The route chosen for the ride (spec 3.2.8 stage 6), a band wide
    /// enough to see: (lat, lon, height m) points.
    pub route: Vec<[f64; 3]>,
    /// The picked point (lat, lon).
    pub pick: Option<(f64, f64)>,
    /// Where on the road the ride starts (lat, lon), when known.
    pub snapped: Option<(f64, f64)>,
    /// Whether the picked point is in a built world (the pin's colour).
    pub built: bool,
    /// Bumped whenever `areas`, `roads`, `far_roads` or `route` change (the
    /// meshes are remade).
    pub revision: u64,
    /// The name files of what the camera sees (spec 4.7.5 E4, 3.2.1 Q1):
    /// their places and roads are labelled by zoom, decluttered
    /// (`ocw_client::globe::names`).
    pub names: Vec<std::sync::Arc<ocw_world::grid::names::NameIndex>>,
    /// Bumped whenever `names` change (the labels are laid out again).
    pub names_revision: u64,
    /// The download area's blocks as (lat, lon) rings
    /// ([`GlobePurpose::Area`]); bump `revision` when they change.
    pub blocks: Vec<Vec<[f64; 2]>>,
    /// The rectangle being dragged (lat, lon ring), drawn as an outline.
    pub drag: Option<Vec<[f64; 2]>>,
}

/// What the globe shows and where (the region page writes it).
#[derive(Resource, Debug, Clone, Default)]
pub struct GlobeView {
    /// Shown now (everything is made when it opens, dropped when it
    /// closes).
    pub shown: bool,
    /// Where on the window (logical px: left, top, width, height);
    /// `None`: the left two thirds.
    pub rect: Option<[f32; 4]>,
    /// The arrows, + / −, Enter and the pad drive the globe (the page
    /// gives it the focus; `globe show` does).
    pub keys: bool,
    /// The camera and its flight.
    pub globe: Globe,
    /// The pad points with the crosshair (the last input was the pad).
    pub pad_pointer: bool,
    /// The VR controllers drive the globe beside the page (a globe page
    /// open in VR, spec 14I, v-next): the right stick turns, the triggers
    /// zoom, A picks, while the left stick works the list – no focus to
    /// hand over (`keys` stays off).
    pub stick: bool,
    /// The area under the last pick and what it said.
    pub last_pick: Option<String>,
    /// What a pick does (the page sets it).
    pub purpose: GlobePurpose,
    /// Start points picked (lat, lon) and not yet taken
    /// ([`GlobePurpose::StartPoint`]).
    pub picks: Vec<(f64, f64)>,
    /// The bar's first line instead of the selection's (the start
    /// point's).
    pub bar: Option<String>,
    /// [`GlobePurpose::Area`]: a drag draws the rectangle (else it turns
    /// the globe, as everywhere).
    pub area_draws: bool,
    /// The rectangle being dragged: its first and its current corner
    /// (lat, lon).
    pub area_drag: Option<((f64, f64), (f64, f64))>,
    /// Rectangles dragged and not yet taken (first corner, last corner).
    pub area_rects: Vec<((f64, f64), (f64, f64))>,
}

/// The frame times while the globe is shown and what it holds on the GPU
/// (`globe info`; spec 4.7.4 R-3: 60 fps on the desktop, a few MB).
#[derive(Resource, Debug, Clone, Default)]
pub struct GlobeStats {
    /// The last frame times (ms), at most 600.
    pub frames_ms: VecDeque<f32>,
    /// Bytes of the meshes, the land texture and the target.
    pub mesh_bytes: usize,
    pub texture_bytes: usize,
    pub target_bytes: usize,
    /// How long opening took (ms: decoding, the mask, the meshes).
    pub open_ms: f64,
    pub land_rings: usize,
    pub border_strips: usize,
    pub areas: usize,
}

impl GlobeStats {
    /// (mean fps, 95th percentile frame time ms) of the frames recorded.
    pub fn fps(&self) -> Option<(f64, f64)> {
        if self.frames_ms.len() < 10 {
            return None;
        }
        let mut v: Vec<f32> = self.frames_ms.iter().copied().collect();
        let mean = v.iter().map(|x| f64::from(*x)).sum::<f64>() / v.len() as f64;
        v.sort_by(f32::total_cmp);
        let p95 = f64::from(v[(v.len() * 95 / 100).min(v.len() - 1)]);
        Some((1000.0 / mean, p95))
    }

    pub fn gpu_bytes(&self) -> usize {
        self.mesh_bytes + self.texture_bytes + self.target_bytes
    }
}

/// A step of `globe tour` (the art project's video).
#[derive(Debug, Clone)]
enum TourStep {
    Fly(GlobeCamera),
    Frame(String),
    Wait(f64),
    Choose(String),
    PickAt(f64, f64),
}

#[derive(Resource, Default)]
struct Tour {
    steps: VecDeque<TourStep>,
    wait: f64,
}

/// The made scene.
#[derive(Resource, Default)]
struct Scene {
    root: Option<Entity>,
    camera: Option<Entity>,
    light: Option<Entity>,
    image: Option<Handle<Image>>,
    size: UVec2,
    statics: Vec<Entity>,
    dynamic: Vec<Entity>,
    labels: Vec<Entity>,
    /// The place and road names' labels (spec 4.7.5 E4).
    names: Vec<Entity>,
    bar: Option<Entity>,
    cross: Option<Entity>,
    /// The picked point's pin and the road point's dot (UI nodes over the
    /// picture, so the terrain of the near view never hides them).
    pins: [Option<Entity>; 2],
    /// The start-point marks' meshes and what they were made for.
    marks: Vec<Entity>,
    marks_for: Option<(u64, bool, u64, i32)>,
    marks_bytes: usize,
    /// (selection revision, cached states, outlined parent) the dynamic
    /// layers were made for, and the zoom bucket.
    made_for: Option<(u64, String)>,
    zoom_bucket: i32,
    /// Fills by key, triangulated once (uv per degree 1).
    fills: HashMap<String, MeshData>,
    hatch: Option<Handle<Image>>,
    static_bytes: usize,
}

/// The pointer's gesture and the touch's pinch.
#[derive(Resource, Default)]
struct Pointer {
    gesture: Gesture,
    pinch: Option<f64>,
    trigger_rest: [Option<f32>; 2],
    /// Where a drawing drag started (lat, lon; [`GlobePurpose::Area`]).
    area_from: Option<(f64, f64)>,
    /// The VR laser pointer's trigger held the globe last frame.
    ray_down: bool,
}

/// A press at `at` on the area page: a drag from there draws.
fn area_press(view: &GlobeView, pointer: &mut Pointer, vp: Viewport, at: [f64; 2]) {
    pointer.area_from = (view.purpose == GlobePurpose::Area && view.area_draws)
        .then(|| view.globe.camera.pick(vp, at[0], at[1]))
        .flatten();
}

/// A drag to `at` on the area page: the rectangle follows instead of the
/// globe turning. `false`: not drawing (the drag turns).
fn area_move(view: &mut GlobeView, pointer: &Pointer, vp: Viewport, at: [f64; 2]) -> bool {
    let Some(from) = pointer.area_from else {
        return false;
    };
    if let Some(now) = view.globe.camera.pick(vp, at[0], at[1]) {
        view.area_drag = Some((from, now));
    }
    view.pad_pointer = false;
    true
}

/// The drag ended: the rectangle is handed over.
fn area_release(view: &mut GlobeView, pointer: &mut Pointer) {
    if pointer.area_from.take().is_some()
        && let Some(r) = view.area_drag.take()
    {
        view.area_rects.push(r);
    }
}

/// The globe, its input and its console command.
pub struct GlobePlugin;

impl Plugin for GlobePlugin {
    fn build(&self, app: &mut App) {
        crate::region_select::init(app);
        // The near 3D view from the far view's pyramid (S-3b).
        crate::globe_near::plugin(app);
        app.init_resource::<GlobeView>()
            .init_resource::<GlobeMarks>()
            .init_resource::<GlobeStats>()
            .init_resource::<Tour>()
            .init_resource::<Scene>()
            .init_resource::<Pointer>()
            .init_resource::<GlobePad>()
            .add_systems(
                Update,
                (
                    open_close,
                    follow_selection,
                    tour,
                    fly,
                    place_camera,
                    layers,
                    marks,
                    labels,
                    pins,
                    measure,
                )
                    .chain()
                    // Not in headless tests without rendering.
                    .run_if(resource_exists::<Assets<Mesh>>),
            )
            // The input runs headless too (the menu walks, the VR glue's
            // tests): it draws nothing.
            .add_systems(
                Update,
                (vr_globe, globe_pad, input)
                    .chain()
                    .after(open_close)
                    .before(follow_selection),
            );
        add_command(app);
    }
}

/// The pads' input for the globe this frame: the one seam that the
/// gamepads (while the globe has the keys, [`GlobeView::keys`]: the left
/// stick turns, the triggers zoom, South picks) and the VR controllers
/// (while a globe page is open in VR, [`GlobeView::stick`]: the right
/// stick turns, the right trigger zooms in and the left out, A picks;
/// `ocw_xr::controllers::globe_sticks`) both fill; [`input`] reads only
/// this, at the same rates for both.
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq)]
pub struct GlobePad {
    /// −1 … 1 each: x spins, y tilts.
    pub turn: [f32; 2],
    /// −1 … 1: in (+) or out (−), [`KEY_ZOOM_PER_S`] at full pull.
    pub zoom: f32,
    /// Pick at the crosshair (pressed this frame).
    pub pick: bool,
    /// The VR laser pointer on the globe (14I stage 2): where its dot is
    /// (a share of the globe's picture) and whether the trigger holds it –
    /// a grab turns the globe as a mouse drag does, a short pull picks the
    /// point under the dot.
    pub ray: Option<ocw_xr::pointer::GlobeGrab>,
}

/// The globe's controls in VR, one line for the menu's hint and the bike
/// computer (spec 14I; stage 2: the laser pointer's trigger picks under
/// the dot and drags to turn, the right stick turns and – on the globe –
/// zooms, the other trigger zooms out, A still picks at the crosshair).
pub fn vr_hint(purpose: GlobePurpose) -> &'static str {
    match purpose {
        GlobePurpose::StartPoint => {
            "Trigger: ride from here · drag: turn · R stick: turn, zoom · L trigger: out · A: crosshair · B: back"
        }
        GlobePurpose::Regions => {
            "Trigger: pick · drag: turn · R stick: turn, zoom · L trigger: out · A: crosshair · B: back"
        }
        GlobePurpose::Area => {
            "Trigger: block · drag: turn · R stick: turn, zoom · L trigger: out · A: crosshair · B: back"
        }
    }
}

/// A globe page open in VR (the menu open, the globe beside it, the
/// headset's controllers there): the controllers drive the globe
/// ([`GlobeView::stick`]) and the renderer keeps their right stick,
/// triggers and A from the ride and the menu (`VrSession::globe_open`);
/// the page's hint goes to the bike computer.
fn vr_globe(
    mut view: ResMut<GlobeView>,
    vr: Option<ResMut<ocw_render::vr::VrSession>>,
    menu: Option<Res<ocw_render::menu::MenuView>>,
) {
    let Some(mut vr) = vr else {
        if view.stick {
            view.stick = false;
        }
        return;
    };
    let stick = view.shown && vr.controllers.is_some() && menu.is_some_and(|m| m.open);
    if view.stick != stick {
        view.stick = stick;
    }
    if stick && view.keys {
        view.keys = false;
    }
    if vr.globe_open != stick {
        vr.globe_open = stick;
    }
    let hint = if stick { vr_hint(view.purpose) } else { "" };
    if vr.page_hint != hint {
        vr.page_hint = hint.to_string();
    }
}

/// Fills [`GlobePad`] from the gamepads and the VR controllers.
fn globe_pad(
    mut view: ResMut<GlobeView>,
    mut pointer: ResMut<Pointer>,
    mut out: ResMut<GlobePad>,
    pads: Query<&Gamepad>,
    vr: Option<Res<ocw_render::vr::VrSession>>,
    laser: Option<Res<ocw_render::vr::pointer::VrPointer>>,
    mut a_was: Local<bool>,
) {
    *out = GlobePad::default();
    if view.keys {
        let mut rest = pointer.trigger_rest;
        for p in &pads {
            let axis = |a| p.get(a).unwrap_or(0.0);
            let (sx, sy) = (axis(GamepadAxis::LeftStickX), axis(GamepadAxis::LeftStickY));
            if sx.hypot(sy) > 0.15 {
                out.turn[0] += sx;
                out.turn[1] += sy;
            }
            let rt = ocw_client::input::trigger_pull(
                p.get(GamepadButton::RightTrigger2).unwrap_or(0.0),
                &mut rest[0],
            );
            let lt = ocw_client::input::trigger_pull(
                p.get(GamepadButton::LeftTrigger2).unwrap_or(0.0),
                &mut rest[1],
            );
            out.zoom += rt - lt;
            out.pick |= p.just_pressed(GamepadButton::South);
        }
        pointer.trigger_rest = rest;
    }
    // The laser pointer (stage 2): the hand whose ray is on the panel and
    // the globe under its dot or grabbed.
    let (hand, ray) = laser.as_deref().map_or((None, None), |p| (p.hand, p.globe));
    let sticks = vr
        .as_deref()
        .and_then(|v| v.controllers)
        .filter(|_| view.stick)
        .map(|c| ocw_xr::controllers::globe_sticks_pointing(&c, hand, ray.is_some()))
        .unwrap_or_default();
    if view.stick {
        out.turn[0] += sticks.turn[0];
        out.turn[1] += sticks.turn[1];
        out.zoom += sticks.zoom;
        out.pick |= sticks.pick && !*a_was;
        out.ray = ray;
    }
    *a_was = sticks.pick;
    out.turn = out.turn.map(|v| v.clamp(-1.0, 1.0));
    out.zoom = out.zoom.clamp(-1.0, 1.0);
    if out.pick && view.stick {
        view.pad_pointer = true;
    }
}

/// The pads' and the VR controllers' globe input and the input itself,
/// without the drawing (both apps' [`GlobePlugin`]; the tests of the VR
/// glue add only this).
pub fn input_plugin(app: &mut App) {
    crate::region_select::init(app);
    app.init_resource::<GlobeView>()
        .init_resource::<Pointer>()
        .init_resource::<GlobePad>()
        .add_systems(Update, (vr_globe, globe_pad, input).chain());
}

/// The globe's place on the window (logical px) and its pixel size.
fn rect_of(view: &GlobeView, window: Option<&Window>) -> ([f32; 4], UVec2) {
    let (w, h, s) = window.map_or((1280.0, 720.0, 1.0), |w| {
        (w.width(), w.height(), w.scale_factor())
    });
    let r = view.rect.unwrap_or([0.0, 0.0, (w * 2.0 / 3.0).round(), h]);
    let px = UVec2::new(
        ((r[2] * s).round() as u32).max(16),
        ((r[3] * s).round() as u32).max(16),
    );
    (r, px)
}

fn viewport(r: [f32; 4]) -> Viewport {
    Viewport::new(f64::from(r[2]), f64::from(r[3]))
}

pub(crate) fn to_mesh(m: &MeshData, topology: PrimitiveTopology) -> Mesh {
    let mut out = Mesh::new(topology, RenderAssetUsages::RENDER_WORLD);
    out.insert_attribute(Mesh::ATTRIBUTE_POSITION, m.positions.clone());
    let normals = if m.normals.len() == m.positions.len() {
        m.normals.clone()
    } else {
        m.positions
            .iter()
            .map(|p| Vec3::from(*p).normalize_or_zero().to_array())
            .collect()
    };
    out.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    if m.uvs.len() == m.positions.len() {
        out.insert_attribute(Mesh::ATTRIBUTE_UV_0, m.uvs.clone());
    }
    if !m.indices.is_empty() {
        out.insert_indices(Indices::U32(m.indices.clone()));
    }
    out
}

fn line_mesh(positions: Vec<[f32; 3]>) -> (Mesh, usize) {
    let m = MeshData {
        positions,
        ..default()
    };
    let bytes = m.positions.len() * 24;
    (to_mesh(&m, PrimitiveTopology::LineList), bytes)
}

fn flat(color: Color, alpha: AlphaMode) -> StandardMaterial {
    StandardMaterial {
        base_color: color,
        unlit: true,
        alpha_mode: alpha,
        cull_mode: None,
        ..default()
    }
}

/// The land texture: ocean and land colours of the mask.
fn land_image() -> Image {
    let ne = natural_earth::bundled();
    let mask = ne.land_mask(LAND_W as usize, LAND_H as usize);
    let mut rgba = Vec::with_capacity(mask.len() * 4);
    for m in mask {
        let c = if m > 0 { LAND } else { OCEAN };
        rgba.extend([c[0], c[1], c[2], 255]);
    }
    let mut img = Image::new(
        Extent3d {
            width: LAND_W,
            height: LAND_H,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        rgba,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD,
    );
    img.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
        address_mode_u: ImageAddressMode::Repeat,
        mag_filter: ImageFilterMode::Linear,
        min_filter: ImageFilterMode::Linear,
        ..default()
    });
    img
}

/// Diagonal stripes (the hatching of partly cached areas).
fn hatch_image() -> Image {
    const N: u32 = 16;
    let mut rgba = Vec::with_capacity((N * N * 4) as usize);
    for y in 0..N {
        for x in 0..N {
            let on = (x + y) % N < 6;
            rgba.extend([255, 255, 255, if on { 255 } else { 0 }]);
        }
    }
    let mut img = Image::new(
        Extent3d {
            width: N,
            height: N,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        rgba,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD,
    );
    img.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
        address_mode_u: ImageAddressMode::Repeat,
        address_mode_v: ImageAddressMode::Repeat,
        mag_filter: ImageFilterMode::Nearest,
        min_filter: ImageFilterMode::Linear,
        ..default()
    });
    img
}

fn target_image(size: UVec2, on_gl: bool) -> Image {
    Image::new_target_texture(
        size.x,
        size.y,
        ocw_render::webgl::target_format(on_gl),
        None,
    )
}

type Assets3<'w> = (
    ResMut<'w, Assets<Mesh>>,
    ResMut<'w, Assets<StandardMaterial>>,
    ResMut<'w, Assets<Image>>,
);

/// Makes the scene when the globe opens, drops it when it closes, and
/// follows the window's size.
#[allow(clippy::too_many_arguments)]
fn open_close(
    mut commands: Commands,
    view: Res<GlobeView>,
    mut scene: ResMut<Scene>,
    mut stats: ResMut<GlobeStats>,
    mut index: ResMut<RegionIndex>,
    windows: Query<&Window, With<PrimaryWindow>>,
    gl: Option<Res<ocw_render::webgl::OnWebGl>>,
    (mut meshes, mut materials, mut images): Assets3,
    mut nodes: Query<&mut Node>,
) {
    let window = windows.iter().next();
    if !view.shown {
        if scene.root.is_some() {
            close(&mut commands, &mut scene, &mut images);
            stats.frames_ms.clear();
        }
        return;
    }
    let on_gl = gl.is_some_and(|g| g.0);
    let (r, size) = rect_of(&view, window);
    if let Some(root) = scene.root {
        // Follow the window: the node's place, a new target on a resize.
        if let Ok(mut n) = nodes.get_mut(root) {
            let want = (px(r[0]), px(r[1]), px(r[2]), px(r[3]));
            if (n.left, n.top, n.width, n.height) != want {
                (n.left, n.top, n.width, n.height) = want;
            }
        }
        if size != scene.size
            && let Some(h) = scene.image.clone()
        {
            if let Some(mut img) = images.get_mut(&h) {
                *img = target_image(size, on_gl);
            }
            scene.size = size;
            stats.target_bytes = target_bytes(size, on_gl);
        }
        return;
    }
    let t0 = web_time::Instant::now();
    let image = images.add(target_image(size, on_gl));
    scene.image = Some(image.clone());
    scene.size = size;
    let layer = RenderLayers::layer(GLOBE_LAYER);
    // No MSAA: four samples of colour and depth would take 35 of the
    // globe's MB at 1067 × 900 (measured, v8.38); the lines stay 1 px.
    let msaa = Msaa::Off;
    let cam = view.globe.camera;
    scene.camera = Some(
        commands
            .spawn((
                Camera3d::default(),
                Camera {
                    order: CAMERA_ORDER,
                    clear_color: ClearColorConfig::Custom(SPACE),
                    ..default()
                },
                RenderTarget::Image(image.clone().into()),
                Projection::Perspective(PerspectiveProjection {
                    fov: (ocw_client::globe::camera::FOV_Y_DEG as f32).to_radians(),
                    near: cam.near_km() as f32,
                    ..default()
                }),
                camera_transform(&cam),
                Tonemapping::None,
                bevy::camera::Exposure { ev100: 0.0 },
                AmbientLight {
                    color: Color::WHITE,
                    brightness: 0.45,
                    ..default()
                },
                msaa,
                layer.clone(),
                Name::new("globe camera"),
            ))
            .id(),
    );
    scene.light = Some(
        commands
            .spawn((
                DirectionalLight {
                    illuminance: 2.6,
                    shadow_maps_enabled: false,
                    ..default()
                },
                light_transform(&cam),
                layer.clone(),
            ))
            .id(),
    );
    // The static layers: the sphere, the coasts and borders, the tiles.
    let ne = natural_earth::bundled();
    let land = images.add(land_image());
    let sphere = mesh::sphere(STACKS, SECTORS);
    let mut bytes = sphere.bytes();
    let mut statics = vec![
        commands
            .spawn((
                Mesh3d(meshes.add(to_mesh(&sphere, PrimitiveTopology::TriangleList))),
                MeshMaterial3d(materials.add(StandardMaterial {
                    base_color_texture: Some(land),
                    perceptual_roughness: 0.9,
                    reflectance: 0.15,
                    ..default()
                })),
                Transform::default(),
                layer.clone(),
            ))
            .id(),
    ];
    let coast = mesh::lines(
        ne.land.iter().map(Vec::as_slice),
        true,
        LIFT_LINES,
        60.0,
        |a, b| is_cut_edge(*a, *b),
    );
    let borders = mesh::lines(
        ne.borders.iter().map(Vec::as_slice),
        false,
        LIFT_LINES,
        60.0,
        |_, _| false,
    );
    for (pos, color) in [(coast, COAST), (borders, BORDER)] {
        let (m, b) = line_mesh(pos);
        bytes += b;
        statics.push(
            commands
                .spawn((
                    Mesh3d(meshes.add(m)),
                    MeshMaterial3d(materials.add(flat(color, AlphaMode::Opaque))),
                    Transform::default(),
                    layer.clone(),
                ))
                .id(),
        );
    }
    let idx = index.get();
    // The tiles the download pages offer, from the index the app shipped
    // with. What can be ridden is the server's list (`GlobeMarks::areas`),
    // so Where to ride never draws these.
    if let Some(idx) = idx
        .as_ref()
        .filter(|_| view.purpose != GlobePurpose::StartPoint)
    {
        let built = materials.add(flat(BUILT, AlphaMode::Opaque));
        for w in &idx.worlds {
            let t = mesh::tiles(w, LIFT_TILES, 8);
            bytes += t.bytes();
            statics.push(
                commands
                    .spawn((
                        Mesh3d(meshes.add(to_mesh(&t, PrimitiveTopology::TriangleList))),
                        MeshMaterial3d(built.clone()),
                        Transform::default(),
                        layer.clone(),
                    ))
                    .id(),
            );
        }
    }
    scene.statics = statics;
    scene.static_bytes = bytes;
    scene.marks_bytes = 0;
    scene.hatch = Some(images.add(hatch_image()));
    // The UI: the picture, the names, the crosshair, the bar.
    let root = commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                left: px(r[0]),
                top: px(r[1]),
                width: px(r[2]),
                height: px(r[3]),
                overflow: Overflow::clip(),
                ..default()
            },
            ImageNode::new(image),
            GlobalZIndex(GLOBE_Z),
            Name::new("globe"),
            // (A page of the menu.)
            ocw_render::junction_clear::OpenedOverRide,
            // The VR laser pointer finds the globe's picture by it.
            ocw_render::vr::pointer::VrPointerGlobe,
        ))
        .id();
    let font = |vh: f32| TextFont {
        font_size: FontSize::Vh(vh),
        ..default()
    };
    let mut labels = Vec::with_capacity(LABELS);
    for _ in 0..LABELS {
        labels.push(
            commands
                .spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        display: Display::None,
                        padding: UiRect::axes(px(3), px(1)),
                        ..default()
                    },
                    Text::new(""),
                    font(1.7),
                    TextColor(Color::WHITE),
                    BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.45)),
                    ChildOf(root),
                ))
                .id(),
        );
    }
    scene.labels = labels;
    let mut names = Vec::with_capacity(ocw_client::globe::names::MAX_LABELS);
    for _ in 0..ocw_client::globe::names::MAX_LABELS {
        names.push(
            commands
                .spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        display: Display::None,
                        padding: UiRect::axes(px(3), px(0)),
                        ..default()
                    },
                    Text::new(""),
                    font(NAME_VH),
                    TextColor(Color::WHITE),
                    BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.38)),
                    ChildOf(root),
                    Name::new("globe name"),
                ))
                .id(),
        );
    }
    scene.names = names;
    scene.cross = Some(
        commands
            .spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: percent(50),
                    top: percent(50),
                    width: px(18),
                    height: px(18),
                    margin: UiRect::new(px(-9), px(0), px(-9), px(0)),
                    border: UiRect::all(px(2)),
                    border_radius: BorderRadius::MAX,
                    display: Display::None,
                    ..default()
                },
                BorderColor::all(Color::WHITE),
                ChildOf(root),
            ))
            .id(),
    );
    scene.bar = Some(
        commands
            .spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: px(12),
                    bottom: px(10),
                    ..default()
                },
                Text::new(""),
                font(1.8),
                TextColor(Color::srgb(0.92, 0.92, 0.92)),
                ChildOf(root),
            ))
            .id(),
    );
    scene.pins = [
        Some(
            commands
                .spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        width: px(22),
                        height: px(22),
                        margin: UiRect::new(px(-11), px(0), px(-11), px(0)),
                        border: UiRect::all(px(3)),
                        border_radius: BorderRadius::MAX,
                        display: Display::None,
                        ..default()
                    },
                    BorderColor::all(PIN_EDGE),
                    BackgroundColor(PIN_BUILT),
                    ChildOf(root),
                    Name::new("globe start pin"),
                ))
                .id(),
        ),
        Some(
            commands
                .spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        width: px(12),
                        height: px(12),
                        margin: UiRect::new(px(-6), px(0), px(-6), px(0)),
                        border: UiRect::all(px(2)),
                        border_radius: BorderRadius::MAX,
                        display: Display::None,
                        ..default()
                    },
                    BorderColor::all(Color::BLACK),
                    BackgroundColor(ROAD_DOT),
                    ChildOf(root),
                    Name::new("globe road point"),
                ))
                .id(),
        ),
    ];
    scene.root = Some(root);
    scene.made_for = None;
    scene.marks_for = None;
    stats.frames_ms.clear();
    stats.texture_bytes = (LAND_W * LAND_H * 4 + 16 * 16 * 4) as usize;
    stats.target_bytes = target_bytes(size, on_gl);
    stats.mesh_bytes = bytes;
    stats.land_rings = ne.land.len();
    stats.border_strips = ne.borders.len();
    stats.areas = idx.as_ref().map_or(0, |i| i.areas.len());
    stats.open_ms = t0.elapsed().as_secs_f64() * 1000.0;
    info!(
        "globe: open in {:.0} ms – {} land rings, {} border strips, {} areas, {:.1} MB on the GPU",
        stats.open_ms,
        stats.land_rings,
        stats.border_strips,
        stats.areas,
        stats.gpu_bytes() as f64 / 1e6
    );
}

/// The target's colour and depth in bytes.
fn target_bytes(size: UVec2, _on_gl: bool) -> usize {
    let px = (size.x * size.y) as usize;
    px * 4 * 2
}

fn close(commands: &mut Commands, scene: &mut Scene, images: &mut Assets<Image>) {
    for e in scene
        .root
        .take()
        .into_iter()
        .chain(scene.camera.take())
        .chain(scene.light.take())
        .chain(scene.statics.drain(..))
        .chain(scene.dynamic.drain(..))
        .chain(scene.marks.drain(..))
    {
        commands.entity(e).despawn();
    }
    scene.labels.clear();
    scene.names.clear();
    scene.bar = None;
    scene.cross = None;
    scene.pins = [None, None];
    scene.marks_for = None;
    scene.fills.clear();
    scene.made_for = None;
    if let Some(h) = scene.image.take() {
        images.remove(&h);
    }
    if let Some(h) = scene.hatch.take() {
        images.remove(&h);
    }
}

fn camera_transform(cam: &GlobeCamera) -> Transform {
    let (_, north, _) = cam.basis();
    let eye = Vec3::from(cam.eye().map(|v| v as f32));
    Transform::from_translation(eye).looking_at(Vec3::ZERO, Vec3::from(north.map(|v| v as f32)))
}

/// The light comes from over the viewer's left shoulder.
fn light_transform(cam: &GlobeCamera) -> Transform {
    let (east, north, down) = cam.basis();
    let from =
        Vec3::from([0, 1, 2].map(|i| (-down[i] * 1.0 + north[i] * 0.45 - east[i] * 0.35) as f32));
    Transform::from_translation(from * 10.0).looking_at(Vec3::ZERO, Vec3::Y)
}

/// The pointer inside the globe (logical px of its viewport).
fn local(p: Vec2, r: [f32; 4]) -> Option<[f64; 2]> {
    let (x, y) = (p.x - r[0], p.y - r[1]);
    (x >= 0.0 && y >= 0.0 && x < r[2] && y < r[3]).then(|| [f64::from(x), f64::from(y)])
}

/// Applies a pick: the selection follows (or "Not built yet").
fn apply_pick(
    index: &AreaIndex,
    view: &mut GlobeView,
    sel: &mut RegionSelect,
    at: [f64; 2],
    vp: Viewport,
) {
    let cam = view.globe.camera;
    let said = match view::pick(index, &cam, vp, at[0], at[1]) {
        Pick::Space => return,
        Pick::NotBuilt { lat, lon } => {
            sel.pick(None);
            format!("not built yet ({lat:.3}, {lon:.3})")
        }
        Pick::Area(a) => {
            sel.pick(Some(&a.id));
            format!("{} ({})", a.display_name(), a.id)
        }
    };
    view.last_pick = Some(said);
}

#[allow(clippy::too_many_arguments)]
fn input(
    mut view: ResMut<GlobeView>,
    mut sel: ResMut<RegionSelect>,
    mut index: ResMut<RegionIndex>,
    mut pointer: ResMut<Pointer>,
    windows: Query<&Window, With<PrimaryWindow>>,
    buttons: Option<Res<ButtonInput<MouseButton>>>,
    keys: Option<Res<ButtonInput<KeyCode>>>,
    scroll: Option<Res<AccumulatedMouseScroll>>,
    touches: Option<Res<Touches>>,
    pad_in: Res<GlobePad>,
    console: Option<Res<ConsoleState>>,
    time: Res<Time>,
) {
    if !view.shown {
        pointer.gesture.cancel();
        pointer.pinch = None;
        pointer.area_from = None;
        if view.area_drag.is_some() {
            view.area_drag = None;
        }
        return;
    }
    let window = windows.iter().next();
    let (r, _) = rect_of(&view, window);
    let vp = viewport(r);
    let dt = f64::from(time.delta_secs());
    let mut clicks: Vec<[f64; 2]> = Vec::new();
    // The mouse.
    let cursor = window.and_then(Window::cursor_position);
    if let Some(b) = buttons.as_deref() {
        if b.just_pressed(MouseButton::Left)
            && let Some(at) = cursor.and_then(|c| local(c, r))
        {
            pointer.gesture.press(at);
            area_press(&view, &mut pointer, vp, at);
        }
        if pointer.gesture.is_down()
            && !pointer.ray_down
            && let Some(c) = cursor
        {
            let at = [f64::from(c.x - r[0]), f64::from(c.y - r[1])];
            if let Some(d) = pointer.gesture.move_to(at)
                && !area_move(&mut view, &pointer, vp, at)
            {
                view.globe.take_over().drag(vp, d[0], d[1]);
                view.pad_pointer = false;
            }
            if b.just_released(MouseButton::Left) {
                if let Some(p) = pointer.gesture.release(at) {
                    clicks.push(p);
                    view.pad_pointer = false;
                    pointer.area_from = None;
                    view.area_drag = None;
                }
                area_release(&mut view, &mut pointer);
            }
        }
    }
    // The VR laser pointer (14I stage 2): like the mouse – the trigger
    // pulled on the globe presses there, a drag turns it (grab and turn),
    // let go without a drag it picks the point under the dot.
    let ray = pad_in.ray;
    let ray_down = ray.is_some_and(|g| g.down);
    if let Some(g) = ray {
        let at = [
            f64::from(g.at[0]) * vp.width,
            f64::from(g.at[1]) * vp.height,
        ];
        let inside = (0.0..1.0).contains(&g.at[0]) && (0.0..1.0).contains(&g.at[1]);
        if ray_down && !pointer.ray_down && inside {
            pointer.gesture.press(at);
            area_press(&view, &mut pointer, vp, at);
        }
        if pointer.gesture.is_down() {
            if let Some(d) = pointer.gesture.move_to(at)
                && !area_move(&mut view, &pointer, vp, at)
            {
                view.globe.take_over().drag(vp, d[0], d[1]);
            }
            view.pad_pointer = false;
            if !ray_down && pointer.ray_down {
                if let Some(p) = pointer.gesture.release(at) {
                    clicks.push(p);
                    pointer.area_from = None;
                    view.area_drag = None;
                }
                area_release(&mut view, &mut pointer);
            }
        }
    } else if pointer.ray_down && pointer.gesture.is_down() {
        // The pointer left the menu while it held the globe.
        pointer.gesture.cancel();
        pointer.area_from = None;
        view.area_drag = None;
    }
    pointer.ray_down = ray_down;
    if let (Some(s), Some(c)) = (scroll.as_deref(), cursor)
        && s.delta.y != 0.0
        && local(c, r).is_some()
    {
        let notches = match s.unit {
            MouseScrollUnit::Line => f64::from(s.delta.y),
            MouseScrollUnit::Pixel => f64::from(s.delta.y) / 40.0,
        };
        view.globe.take_over().zoom(WHEEL_ZOOM.powf(notches));
    }
    // Touch: one finger turns or taps, two pinch.
    if let Some(t) = touches.as_deref() {
        let fingers: Vec<_> = t.iter().collect();
        match fingers.as_slice() {
            [f] => {
                let at = f.position();
                if t.just_pressed(f.id())
                    && let Some(p) = local(at, r)
                {
                    pointer.gesture.press(p);
                    area_press(&view, &mut pointer, vp, p);
                }
                let here = [f64::from(at.x - r[0]), f64::from(at.y - r[1])];
                if let Some(d) = pointer.gesture.move_to(here)
                    && !area_move(&mut view, &pointer, vp, here)
                {
                    view.globe.take_over().drag(vp, d[0], d[1]);
                }
                pointer.pinch = None;
            }
            [a, b, ..] => {
                pointer.gesture.cancel();
                pointer.area_from = None;
                view.area_drag = None;
                let d = f64::from(a.position().distance(b.position()));
                if let Some(before) = pointer.pinch {
                    view.globe.take_over().zoom(pinch_zoom(before, d));
                }
                pointer.pinch = Some(d);
            }
            [] => pointer.pinch = None,
        }
        for f in t.iter_just_released() {
            // A tap shorter than a frame (a slow device, a stall) was never
            // among the fingers down: its press counts here.
            if t.just_pressed(f.id())
                && t.iter().next().is_none()
                && let Some(p) = local(f.start_position(), r)
            {
                pointer.gesture.press(p);
                area_press(&view, &mut pointer, vp, p);
            }
            let at = [
                f64::from(f.position().x - r[0]),
                f64::from(f.position().y - r[1]),
            ];
            if let Some(p) = pointer.gesture.release(at) {
                clicks.push(p);
                pointer.area_from = None;
                view.area_drag = None;
            }
            area_release(&mut view, &mut pointer);
        }
    }
    // Keys and the pad, while the globe has the focus.
    let console_open = console.is_some_and(|c| c.is_open());
    if (view.keys || view.stick) && !console_open {
        let (mut x, mut y, mut zoom) = (0.0f64, 0.0f64, 0.0f64);
        let mut pick_centre = false;
        if let Some(k) = keys.as_deref() {
            let on = |c: &[KeyCode]| k.any_pressed(c.iter().copied());
            x += f64::from(on(&[KeyCode::ArrowRight]) as u8)
                - f64::from(on(&[KeyCode::ArrowLeft]) as u8);
            y += f64::from(on(&[KeyCode::ArrowUp]) as u8)
                - f64::from(on(&[KeyCode::ArrowDown]) as u8);
            zoom += f64::from(on(&[KeyCode::Equal, KeyCode::NumpadAdd, KeyCode::PageUp]) as u8)
                - f64::from(
                    on(&[KeyCode::Minus, KeyCode::NumpadSubtract, KeyCode::PageDown]) as u8,
                );
            pick_centre |= k.just_pressed(KeyCode::Enter) || k.just_pressed(KeyCode::NumpadEnter);
        }
        // The pads: the gamepads or the VR controllers, through one seam.
        let p = *pad_in;
        if p.turn != [0.0; 2] {
            x += f64::from(p.turn[0]);
            y += f64::from(p.turn[1]);
            view.pad_pointer = true;
        }
        zoom += f64::from(p.zoom);
        if p.pick {
            pick_centre = true;
            view.pad_pointer = true;
        }
        if x != 0.0 || y != 0.0 {
            view.globe
                .take_over()
                .turn(vp, x.clamp(-1.0, 1.0), y.clamp(-1.0, 1.0), dt);
        }
        if zoom.abs() > 0.05 {
            view.globe
                .take_over()
                .zoom(KEY_ZOOM_PER_S.powf(zoom.clamp(-1.0, 1.0) * dt));
        }
        if pick_centre {
            clicks.push([vp.width / 2.0, vp.height / 2.0]);
        }
    }
    if clicks.is_empty() {
        return;
    }
    // Change world: the point is a ride's start (`crate::start_pick`);
    // Download for offline: the block there is toggled
    // (`crate::offline_area`).
    if matches!(view.purpose, GlobePurpose::StartPoint | GlobePurpose::Area) {
        let cam = view.globe.camera;
        for at in clicks {
            if let Some(p) = cam.pick(vp, at[0], at[1]) {
                view.picks.push(p);
            }
        }
        return;
    }
    let Some(idx) = index.get() else {
        return;
    };
    for at in clicks {
        apply_pick(&idx, &mut view, &mut sel, at, vp);
    }
}

/// A dropdown's choice (or `globe frame`): the camera flies to it.
fn follow_selection(
    mut view: ResMut<GlobeView>,
    mut sel: ResMut<RegionSelect>,
    mut index: ResMut<RegionIndex>,
    windows: Query<&Window, With<PrimaryWindow>>,
) {
    if !view.shown {
        return;
    }
    let Some(id) = sel.take_frame_request() else {
        return;
    };
    let Some(idx) = index.get() else {
        return;
    };
    let (r, _) = rect_of(&view, windows.iter().next());
    if let Some(to) = view::frame(&idx, &id, viewport(r)) {
        view.globe.fly_to(to);
    }
}

fn tour(
    mut t: ResMut<Tour>,
    mut view: ResMut<GlobeView>,
    mut sel: ResMut<RegionSelect>,
    mut index: ResMut<RegionIndex>,
    windows: Query<&Window, With<PrimaryWindow>>,
    time: Res<Time>,
) {
    if t.steps.is_empty() || !view.shown || view.globe.flight.is_some() {
        return;
    }
    if t.wait > 0.0 {
        t.wait -= f64::from(time.delta_secs());
        return;
    }
    let Some(step) = t.steps.pop_front() else {
        return;
    };
    let (r, _) = rect_of(&view, windows.iter().next());
    let vp = viewport(r);
    match step {
        TourStep::Fly(c) => view.globe.fly_to(c),
        TourStep::Frame(id) => sel.request_frame(&id),
        TourStep::Wait(s) => t.wait = s,
        TourStep::Choose(id) => sel.choose(Some(&id)),
        TourStep::PickAt(lat, lon) => {
            if let Some(idx) = index.get() {
                let c = view.globe.camera;
                if let Some(p) = c.project(vp, lat, lon) {
                    apply_pick(&idx, &mut view, &mut sel, p, vp);
                }
            }
        }
    }
}

fn fly(mut view: ResMut<GlobeView>, time: Res<Time>) {
    if view.shown && view.globe.flight.is_some() {
        let dt = f64::from(time.delta_secs());
        view.globe.step(dt);
    }
}

fn place_camera(
    view: Res<GlobeView>,
    scene: Res<Scene>,
    mut cams: Query<(&mut Transform, &mut Projection), Without<DirectionalLight>>,
    mut lights: Query<&mut Transform, With<DirectionalLight>>,
) {
    let (Some(cam_e), Some(light_e)) = (scene.camera, scene.light) else {
        return;
    };
    let cam = view.globe.camera;
    if let Ok((mut t, mut p)) = cams.get_mut(cam_e) {
        let want = camera_transform(&cam);
        if *t != want {
            *t = want;
        }
        if let Projection::Perspective(pp) = p.as_mut() {
            let near = cam.near_km() as f32;
            if (pp.near - near).abs() > near * 0.01 {
                pp.near = near;
            }
        }
    }
    if let Ok(mut t) = lights.get_mut(light_e) {
        let want = light_transform(&cam);
        if *t != want {
            *t = want;
        }
    }
}

/// The key of what the dynamic layers show.
fn made_for(sel: &RegionSelect) -> (u64, String) {
    let cached: Vec<String> = sel
        .cached_states()
        .map(|(id, s)| format!("{id}={s:?}"))
        .collect();
    (sel.revision(), cached.join(","))
}

/// The zoom bucket the ribbon's width and the hatching follow (15 %).
fn zoom_bucket(cam: &GlobeCamera) -> i32 {
    (cam.altitude_km.ln() / 1.15f64.ln()).round() as i32
}

/// The fill of polygons (cached by key), with uvs scaled.
fn fill_of(scene: &mut Scene, key: &str, polys: &[Polygon], lift: f64, uv: f32) -> MeshData {
    let base = scene
        .fills
        .entry(key.to_string())
        .or_insert_with(|| mesh::fill(polys, lift, FILL_EDGE_KM, 1.0));
    let mut m = base.clone();
    for t in &mut m.uvs {
        t[0] *= uv;
        t[1] *= uv;
    }
    m
}

/// Remakes the outlines, the selection and the cached fills when the
/// selection, the cached states or the zoom change.
#[allow(clippy::too_many_arguments)]
fn layers(
    mut commands: Commands,
    view: Res<GlobeView>,
    sel: Res<RegionSelect>,
    mut index: ResMut<RegionIndex>,
    mut scene: ResMut<Scene>,
    mut stats: ResMut<GlobeStats>,
    windows: Query<&Window, With<PrimaryWindow>>,
    (mut meshes, mut materials, _images): Assets3,
) {
    if scene.root.is_none() {
        return;
    }
    let cam = view.globe.camera;
    let mut key = made_for(&sel);
    let start = view.purpose != GlobePurpose::Regions;
    if start {
        key.1.push_str("|start");
    }
    let bucket = zoom_bucket(&cam);
    if scene.made_for.as_ref() == Some(&key) && scene.zoom_bucket == bucket {
        return;
    }
    let Some(idx) = index.get() else {
        return;
    };
    scene.made_for = Some(key);
    scene.zoom_bucket = bucket;
    for e in scene.dynamic.drain(..) {
        commands.entity(e).despawn();
    }
    let (r, _) = rect_of(&view, windows.iter().next());
    let vp = viewport(r);
    // Sizes on the screen at this zoom.
    let km_px = cam.km_per_px(vp);
    let hatch_uv = (1.0 / (km_px / 111.0 * 14.0)) as f32;
    let layer = RenderLayers::layer(GLOBE_LAYER);
    let mut bytes = 0usize;
    let mut out: Vec<(Mesh, Handle<StandardMaterial>, PrimitiveTopology)> = Vec::new();
    let mut add =
        |m: MeshData, mat: Handle<StandardMaterial>, topo: PrimitiveTopology, out: &mut Vec<_>| {
            if !m.is_empty() {
                bytes += m.bytes();
                out.push((to_mesh(&m, topo), mat, topo));
            }
        };
    // The cached states.
    let solid = materials.add(flat(CACHED_FILL, AlphaMode::Opaque));
    let hatched = materials.add(StandardMaterial {
        base_color: CACHED_FILL,
        base_color_texture: scene.hatch.clone(),
        unlit: true,
        alpha_mode: AlphaMode::Mask(0.5),
        cull_mode: None,
        ..default()
    });
    let dot_mat = materials.add(flat(UPDATE_DOT, AlphaMode::Opaque));
    let states: Vec<(String, CachedState)> = sel
        .cached_states()
        .map(|(i, s)| (i.to_string(), s))
        .collect();
    for (id, state) in states {
        let Some(s) = Selectable::find(&idx, &id) else {
            continue;
        };
        let outline = s.outline();
        if state.hatched() {
            let m = fill_of(
                &mut scene,
                &format!("{id}/cached"),
                outline,
                LIFT_CACHED,
                hatch_uv,
            );
            add(
                m,
                hatched.clone(),
                PrimitiveTopology::TriangleList,
                &mut out,
            );
        }
        let share = state.solid_share();
        if share >= 1.0 {
            let m = fill_of(
                &mut scene,
                &format!("{id}/solid"),
                outline,
                LIFT_CACHED + 0.02,
                1.0,
            );
            add(m, solid.clone(), PrimitiveTopology::TriangleList, &mut out);
        } else if share > 0.0
            && let Some((s0, n0)) = mesh::lat_range(outline)
        {
            let lat = s0 + (n0 - s0) * f64::from(share);
            let clipped: Vec<Polygon> = outline
                .iter()
                .map(|p| mesh::clip_south_of(p, lat))
                .collect();
            let pct = (share * 100.0).round() as u32;
            let m = fill_of(
                &mut scene,
                &format!("{id}/share{pct}"),
                &clipped,
                LIFT_CACHED + 0.02,
                1.0,
            );
            add(m, solid.clone(), PrimitiveTopology::TriangleList, &mut out);
        }
        if state.update_dot()
            && let Some((lat, lon)) = view::anchor(outline)
        {
            add(
                mesh::dot_at(lat, lon, km_px * 7.0, LIFT_DOT),
                dot_mat.clone(),
                PrimitiveTopology::TriangleList,
                &mut out,
            );
        }
    }
    // The outlines of the level the dropdowns show.
    let shown: Vec<_> = view::outlined(&idx, sel.current())
        .into_iter()
        .filter(|a| view::is_shown(a, &cam, vp))
        .collect();
    let rings: Vec<&[[f64; 2]]> = shown
        .iter()
        .flat_map(|a| a.outline.iter())
        .flat_map(|p| std::iter::once(p.outer.as_slice()).chain(p.holes.iter().map(Vec::as_slice)))
        .collect();
    let lines = mesh::lines(rings.iter().copied(), true, LIFT_OUTLINES, 20.0, |_, _| {
        false
    });
    add(
        MeshData {
            positions: lines,
            ..default()
        },
        materials.add(flat(OUTLINE, AlphaMode::Opaque)),
        PrimitiveTopology::LineList,
        &mut out,
    );
    // The selection: filled, its border bright (1.5 px each side).
    let fill_mat = materials.add(flat(SELECTED_FILL, AlphaMode::Blend));
    let edge_mat = materials.add(flat(SELECTED_EDGE, AlphaMode::Opaque));
    let rest_mat = materials.add(flat(SELECTED_REST, AlphaMode::Blend));
    let built_mat = materials.add(flat(SELECTED_BUILT, AlphaMode::Opaque));
    // The region selection is World → Regions' (Change world picks a
    // start point instead).
    let selected: &[String] = if start { &[] } else { sel.selected() };
    for id in selected {
        let Some(s) = Selectable::find(&idx, id) else {
            continue;
        };
        let m = fill_of(
            &mut scene,
            &format!("{id}/selected"),
            s.outline(),
            LIFT_SELECTED,
            1.0,
        );
        match s {
            // Partly built (4.7.4 Q9 (a)): the rest grey, the built
            // tiles in the selection's colour, the share in its name.
            Selectable::Area(a) if !a.fully_built() => {
                add(
                    m,
                    rest_mat.clone(),
                    PrimitiveTopology::TriangleList,
                    &mut out,
                );
                for t in &a.tiles {
                    if let Some(w) = idx.world(&t.world) {
                        add(
                            mesh::tile_runs(w, &t.tiles, LIFT_SELECTED + 0.03, 8),
                            built_mat.clone(),
                            PrimitiveTopology::TriangleList,
                            &mut out,
                        );
                    }
                }
            }
            _ => add(
                m,
                fill_mat.clone(),
                PrimitiveTopology::TriangleList,
                &mut out,
            ),
        }
        let rings: Vec<&[[f64; 2]]> = s
            .outline()
            .iter()
            .flat_map(|p| {
                std::iter::once(p.outer.as_slice()).chain(p.holes.iter().map(Vec::as_slice))
            })
            .collect();
        add(
            mesh::ribbon(&rings, km_px * 1.5, LIFT_RIBBON, (km_px * 20.0).max(2.0)),
            edge_mat.clone(),
            PrimitiveTopology::TriangleList,
            &mut out,
        );
    }
    for (m, mat, _) in out {
        scene.dynamic.push(
            commands
                .spawn((
                    Mesh3d(meshes.add(m)),
                    MeshMaterial3d(mat),
                    Transform::default(),
                    layer.clone(),
                ))
                .id(),
        );
    }
    stats.mesh_bytes = scene.static_bytes + bytes + scene.marks_bytes;
}

/// What the labels were last drawn for: the camera, the names' revision,
/// the focused name and the bar.
type LabelsShown = (
    GlobeCamera,
    u64,
    Option<String>,
    Option<String>,
    u64,
    Option<(f64, f64)>,
);

/// The names that fit, the crosshair and the bar.
#[allow(clippy::too_many_arguments)]
fn labels(
    view: Res<GlobeView>,
    sel: Res<RegionSelect>,
    mut index: ResMut<RegionIndex>,
    scene: Res<Scene>,
    windows: Query<&Window, With<PrimaryWindow>>,
    mut nodes: Query<&mut Node>,
    mut texts: Query<&mut Text>,
    mut fonts: Query<(&mut TextFont, &mut TextColor)>,
    marks: Res<GlobeMarks>,
    mut last: Local<Option<LabelsShown>>,
    mut names_shown: Local<std::collections::BTreeSet<u64>>,
) {
    let Some(_root) = scene.root else {
        *last = None;
        names_shown.clear();
        return;
    };
    let cam = view.globe.camera;
    let now = (
        cam,
        sel.revision(),
        view.last_pick.clone(),
        view.bar.clone(),
        marks.names_revision,
        marks.pick,
    );
    if last.as_ref() == Some(&now) {
        return;
    }
    *last = Some(now);
    let Some(idx) = index.get() else {
        return;
    };
    let (r, _) = rect_of(&view, windows.iter().next());
    let vp = viewport(r);
    let start = view.purpose != GlobePurpose::Regions;
    let current = if start { None } else { sel.current() };
    let mut areas = view::outlined(&idx, current);
    areas.retain(|a| view::is_shown(a, &cam, vp));
    if let Some(a) = current.and_then(|id| idx.area(id)) {
        // The selection's name first (it wins over its neighbours').
        areas.insert(0, a);
    }
    let found = view::labels(&areas, &cam, vp, CHAR_PX);
    // The place and road names (spec 4.7.5 E4), around the area names
    // and the pins.
    let window_h = windows
        .iter()
        .next()
        .map_or(720.0, |w| f64::from(w.height()));
    let name_char = window_h * NAME_CHAR_PER_H;
    let named = if start && !marks.names.is_empty() {
        let mut keep: Vec<names::LabelBox> = found
            .iter()
            .map(|l| {
                let w = l.text.chars().count() as f64 * CHAR_PX / 2.0 + 4.0;
                [l.at[0] - w, l.at[1] - 10.0, l.at[0] + w, l.at[1] + 10.0]
            })
            .collect();
        // The bar at the bottom (up to four lines of text).
        let bar_h = window_h * 0.018 * 1.3 * 4.0 + 12.0;
        keep.push([0.0, vp.height - bar_h, vp.width, vp.height]);
        for p in [marks.pick, marks.snapped].into_iter().flatten() {
            if let Some(a) = cam.project(vp, p.0, p.1) {
                keep.push([a[0] - 14.0, a[1] - 14.0, a[0] + 14.0, a[1] + 14.0]);
            }
        }
        names::layout(
            marks.names.iter().map(|f| f.as_ref()),
            &cam,
            vp,
            name_char,
            &keep,
            &names_shown,
        )
    } else {
        Vec::new()
    };
    *names_shown = named.iter().map(|l| l.id).collect();
    for (i, e) in scene.names.iter().enumerate() {
        let Ok(mut n) = nodes.get_mut(*e) else {
            continue;
        };
        let Some(l) = named.get(i) else {
            if n.display != Display::None {
                n.display = Display::None;
            }
            continue;
        };
        let b = names::label_box(&l.text, l.at, l.size, name_char);
        n.display = Display::Flex;
        n.left = px(b[0] as f32);
        n.top = px(b[1] as f32);
        if let Ok(mut t) = texts.get_mut(*e)
            && t.0 != l.text
        {
            t.0.clone_from(&l.text);
        }
        if let Ok((mut f, mut c)) = fonts.get_mut(*e) {
            let size = FontSize::Vh(NAME_VH * l.size as f32);
            if f.font_size != size {
                f.font_size = size;
            }
            let want = match l.kind {
                names::NameKind::Place { rank } => NAME_PLACE[usize::from(rank.min(3))],
                names::NameKind::Road { .. } => NAME_ROAD,
            };
            if c.0 != want {
                c.0 = want;
            }
        }
    }
    for (i, e) in scene.labels.iter().enumerate() {
        let Ok(mut n) = nodes.get_mut(*e) else {
            continue;
        };
        match found.get(i) {
            Some(l) => {
                let w = l.text.chars().count() as f64 * CHAR_PX;
                n.display = Display::Flex;
                n.left = px((l.at[0] - w / 2.0) as f32);
                n.top = px((l.at[1] - 9.0) as f32);
                if let Ok(mut t) = texts.get_mut(*e)
                    && t.0 != l.text
                {
                    t.0.clone_from(&l.text);
                }
            }
            None => {
                if n.display != Display::None {
                    n.display = Display::None;
                }
            }
        }
    }
    if let Some(c) = scene.cross
        && let Ok(mut n) = nodes.get_mut(c)
    {
        let want = if view.pad_pointer && (view.keys || view.stick) {
            Display::Flex
        } else {
            Display::None
        };
        if n.display != want {
            n.display = want;
        }
    }
    if let Some(b) = scene.bar
        && let Ok(mut t) = texts.get_mut(b)
    {
        let first = match (sel.notice(), sel.current()) {
            _ if view.bar.is_some() => view.bar.clone().unwrap_or_default(),
            _ if view.purpose == GlobePurpose::Area => area_bar(view.area_draws).into(),
            _ if start => {
                "Drag to turn, scroll to zoom, click a point to start a ride there".into()
            }
            (Some(n), _) => n.to_string(),
            (None, Some(id)) => Selectable::find(&idx, id)
                .map(|s| match s {
                    Selectable::Area(a) => a.label(),
                    Selectable::Ready(r) => format!("{} (ready-made region)", r.display_name()),
                })
                .unwrap_or_default(),
            (None, None) => "Drag to turn, scroll to zoom, click an area to choose it".into(),
        };
        let text =
            format!("{first}\nBoundaries © OpenStreetMap contributors · Made with Natural Earth");
        if t.0 != text {
            t.0 = text;
        }
    }
}

/// The globe's hint line on the Download for offline page: it never
/// speaks of starting a ride, and says what a drag does in the chosen mode.
fn area_bar(draws: bool) -> &'static str {
    if draws {
        "Drag to draw the area, scroll to zoom, click a block at its edge to add or remove it"
    } else {
        "Drag to turn, scroll to zoom, click a block at its edge to add or remove it"
    }
}

/// On the relief, a road piece without heights is split into steps of at
/// most this (km), each laid on the relief's height there.
const RELIEF_STEP_KM: f64 = 0.15;

/// The line list of the roads: on the near view's relief (`on_relief`)
/// at their heights – a point without one (NaN) at the relief's
/// (`sample`), its pieces split so they follow the ground –, else flat
/// just over the sphere.
fn road_positions<'a>(
    lines: impl Iterator<Item = &'a Vec<[f64; 3]>>,
    on_relief: bool,
    sample: &dyn Fn(f64, f64) -> Option<f64>,
) -> Vec<[f32; 3]> {
    use ocw_client::globe::geo::{EARTH_RADIUS_KM, distance_km, scale, unit};
    let flat_r = EARTH_RADIUS_KM + LIFT_ROADS;
    let radius = |lat: f64, lon: f64, h: f64| -> f64 {
        if !on_relief {
            return flat_r;
        }
        let h = if h.is_finite() {
            Some(h)
        } else {
            sample(lat, lon)
        };
        match h {
            Some(h) => {
                EARTH_RADIUS_KM
                    + crate::globe_near::LIFT_KM
                    + h * crate::globe_near::EXAGGERATION / 1000.0
                    + 0.004
            }
            None => flat_r,
        }
    };
    let mut pos: Vec<[f32; 3]> = Vec::new();
    for line in lines {
        for w in line.windows(2) {
            let (a, b) = (w[0], w[1]);
            let steps = if on_relief && !(a[2].is_finite() && b[2].is_finite()) {
                (distance_km((a[0], a[1]), (b[0], b[1])) / RELIEF_STEP_KM)
                    .ceil()
                    .clamp(1.0, 64.0) as usize
            } else {
                1
            };
            let at = |t: f64| -> [f32; 3] {
                let lat = a[0] + (b[0] - a[0]) * t;
                let lon = a[1] + (b[1] - a[1]) * t;
                let h = if t == 0.0 {
                    a[2]
                } else if t == 1.0 {
                    b[2]
                } else if a[2].is_finite() && b[2].is_finite() {
                    a[2] + (b[2] - a[2]) * t
                } else {
                    f64::NAN
                };
                scale(unit(lat, lon), radius(lat, lon, h)).map(|v| v as f32)
            };
            let mut last = at(0.0);
            for i in 1..=steps {
                let next = at(i as f64 / steps as f64);
                pos.push(last);
                pos.push(next);
                last = next;
            }
        }
    }
    pos
}

/// The start-point globe's meshes (spec 3.2.1 *Start point on the
/// globe*): the server's worlds' built areas filled lightly and outlined,
/// the roads near the camera (on the near view's relief when it is drawn).
/// Remade when the marks or the zoom change.
#[allow(clippy::too_many_arguments)] // a Bevy system
fn marks(
    mut commands: Commands,
    view: Res<GlobeView>,
    marks: Res<GlobeMarks>,
    near: Option<Res<crate::globe_near::GlobeNear>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    mut scene: ResMut<Scene>,
    mut stats: ResMut<GlobeStats>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    if scene.root.is_none() {
        return;
    }
    let start = view.purpose == GlobePurpose::StartPoint;
    let area = view.purpose == GlobePurpose::Area;
    let near = near.filter(|n| n.shown != (0, 0));
    let on_relief = near.is_some();
    // Lines without heights follow the relief's tiles as they come.
    let relief_rev = near
        .as_ref()
        .filter(|_| !marks.far_roads.is_empty())
        .map_or(0, |n| n.revision);
    // The area page's marks are told apart by an odd relief key.
    let want = if start {
        // The route's band is as wide on the screen at every height.
        let zoom = if marks.route.is_empty() {
            0
        } else {
            zoom_bucket(&view.globe.camera)
        };
        Some((marks.revision, on_relief, relief_rev, zoom))
    } else if area {
        Some((marks.revision, on_relief, u64::MAX, 0))
    } else {
        None
    };
    if scene.marks_for == want {
        return;
    }
    for e in scene.marks.drain(..) {
        commands.entity(e).despawn();
    }
    scene.marks_for = want;
    if !start && !area {
        stats.mesh_bytes = stats.mesh_bytes.saturating_sub(scene.marks_bytes);
        scene.marks_bytes = 0;
        return;
    }
    let layer = RenderLayers::layer(GLOBE_LAYER);
    let mut bytes = 0usize;
    let mut spawn = |m: Mesh, mat: Handle<StandardMaterial>, scene: &mut Scene| {
        scene.marks.push(
            commands
                .spawn((
                    Mesh3d(meshes.add(m)),
                    MeshMaterial3d(mat),
                    Transform::default(),
                    layer.clone(),
                ))
                .id(),
        );
    };
    if area {
        // Download for offline (4.7.5 O1): the selected blocks filled
        // and outlined, the rectangle being dragged outlined.
        if !marks.blocks.is_empty() {
            let polys: Vec<Polygon> = marks
                .blocks
                .iter()
                .map(|r| Polygon {
                    outer: r.clone(),
                    holes: Vec::new(),
                })
                .collect();
            let fill = mesh::fill(&polys, LIFT_SELECTED, FILL_EDGE_KM, 1.0);
            bytes += fill.bytes();
            spawn(
                to_mesh(&fill, PrimitiveTopology::TriangleList),
                materials.add(flat(SELECTED_FILL, AlphaMode::Blend)),
                &mut scene,
            );
            let edges = mesh::lines(
                marks.blocks.iter().map(Vec::as_slice),
                true,
                LIFT_SELECTED + 0.02,
                2.0,
                |_, _| false,
            );
            let (m, b) = line_mesh(edges);
            bytes += b;
            spawn(
                m,
                materials.add(flat(SELECTED_EDGE, AlphaMode::Opaque)),
                &mut scene,
            );
        }
        if let Some(ring) = &marks.drag {
            let edges = mesh::lines(
                std::iter::once(ring.as_slice()),
                true,
                LIFT_OUTLINES,
                2.0,
                |_, _| false,
            );
            let (m, b) = line_mesh(edges);
            bytes += b;
            spawn(
                m,
                materials.add(flat(OUTLINE, AlphaMode::Opaque)),
                &mut scene,
            );
        }
        stats.mesh_bytes = stats.mesh_bytes.saturating_sub(scene.marks_bytes) + bytes;
        scene.marks_bytes = bytes;
        return;
    }
    if !marks.areas.is_empty() {
        let polys: Vec<Polygon> = marks
            .areas
            .iter()
            .map(|r| Polygon {
                outer: r.clone(),
                holes: Vec::new(),
            })
            .collect();
        let fill = mesh::fill(&polys, LIFT_WORLDS, FILL_EDGE_KM, 1.0);
        bytes += fill.bytes();
        spawn(
            to_mesh(&fill, PrimitiveTopology::TriangleList),
            materials.add(flat(WORLD_FILL, AlphaMode::Blend)),
            &mut scene,
        );
        let edges = mesh::lines(
            marks.areas.iter().map(Vec::as_slice),
            true,
            LIFT_WORLDS + 0.02,
            5.0,
            |_, _| false,
        );
        let (m, b) = line_mesh(edges);
        bytes += b;
        spawn(
            m,
            materials.add(flat(WORLD_EDGE, AlphaMode::Opaque)),
            &mut scene,
        );
    }
    if !(marks.roads.is_empty() && marks.far_roads.is_empty()) {
        let sample = |lat: f64, lon: f64| near.as_ref().and_then(|n| n.height_at(lat, lon));
        let pos = road_positions(
            marks.roads.iter().chain(&marks.far_roads),
            on_relief,
            &sample,
        );
        let (m, b) = line_mesh(pos);
        bytes += b;
        spawn(m, materials.add(flat(ROAD, AlphaMode::Opaque)), &mut scene);
    }
    if marks.route.len() > 1 {
        let colour = materials.add(flat(ROUTE, AlphaMode::Opaque));
        if on_relief {
            let sample = |lat: f64, lon: f64| near.as_ref().and_then(|n| n.height_at(lat, lon));
            let (m, b) = line_mesh(road_positions(
                std::iter::once(&marks.route),
                on_relief,
                &sample,
            ));
            bytes += b;
            spawn(m, colour, &mut scene);
        } else {
            let vp = viewport(rect_of(&view, windows.iter().next()).0);
            let km_px = view.globe.camera.km_per_px(vp);
            let line: Vec<[f64; 2]> = marks.route.iter().map(|p| [p[0], p[1]]).collect();
            // A point per pixel is enough.
            let m = mesh::band(&thinned(&line, km_px), km_px * ROUTE_HALF_PX, LIFT_RIBBON);
            bytes += m.bytes();
            spawn(
                to_mesh(&m, PrimitiveTopology::TriangleList),
                colour,
                &mut scene,
            );
        }
    }
    stats.mesh_bytes = stats.mesh_bytes.saturating_sub(scene.marks_bytes) + bytes;
    scene.marks_bytes = bytes;
}

/// `line` with at least `km` between its points, its ends kept.
fn thinned(line: &[[f64; 2]], km: f64) -> Vec<[f64; 2]> {
    use ocw_client::globe::geo::distance_km;
    let mut out: Vec<[f64; 2]> = Vec::new();
    for (i, p) in line.iter().enumerate() {
        let far = out
            .last()
            .is_none_or(|q| distance_km((q[0], q[1]), (p[0], p[1])) >= km);
        if far || i + 1 == line.len() {
            out.push(*p);
        }
    }
    out
}

/// The start pin and the road point over the picture, where the camera
/// sees them (hidden beyond the horizon or off the view).
fn pins(
    view: Res<GlobeView>,
    marks: Res<GlobeMarks>,
    scene: Res<Scene>,
    windows: Query<&Window, With<PrimaryWindow>>,
    mut nodes: Query<(&mut Node, Option<&mut BackgroundColor>)>,
) {
    if scene.root.is_none() {
        return;
    }
    let (r, _) = rect_of(&view, windows.iter().next());
    let vp = viewport(r);
    let cam = view.globe.camera;
    let start = view.purpose == GlobePurpose::StartPoint;
    let at = [marks.pick, marks.snapped];
    for (k, e) in scene.pins.iter().enumerate() {
        let Some(e) = e else { continue };
        let Ok((mut n, bg)) = nodes.get_mut(*e) else {
            continue;
        };
        let p = at[k]
            .filter(|_| start)
            .and_then(|(lat, lon)| cam.project(vp, lat, lon))
            .filter(|p| p[0] >= 0.0 && p[1] >= 0.0 && p[0] < vp.width && p[1] < vp.height);
        match p {
            Some(p) => {
                let (left, top) = (px(p[0] as f32), px(p[1] as f32));
                if n.display != Display::Flex || n.left != left || n.top != top {
                    n.display = Display::Flex;
                    n.left = left;
                    n.top = top;
                }
                if k == 0
                    && let Some(mut bg) = bg
                {
                    let want = if marks.built {
                        PIN_BUILT
                    } else {
                        PIN_NOT_BUILT
                    };
                    if bg.0 != want {
                        bg.0 = want;
                    }
                }
            }
            None => {
                if n.display != Display::None {
                    n.display = Display::None;
                }
            }
        }
    }
}

fn measure(view: Res<GlobeView>, mut stats: ResMut<GlobeStats>, time: Res<Time<Real>>) {
    if !view.shown {
        return;
    }
    stats.frames_ms.push_back(time.delta_secs() * 1000.0);
    while stats.frames_ms.len() > 600 {
        stats.frames_ms.pop_front();
    }
}

/// `globe info` as JSON.
pub fn info_json(world: &World) -> String {
    let view = world.resource::<GlobeView>();
    let stats = world.resource::<GlobeStats>();
    let sel = world.resource::<RegionSelect>();
    let c = view.globe.camera;
    let fps = stats.fps();
    serde_json::json!({
        "shown": view.shown,
        "camera": {"lat": c.lat, "lon": c.lon, "altitude_km": c.altitude_km},
        "flying": view.globe.flight.is_some(),
        "selected": sel.selected(),
        "notice": sel.notice(),
        "last_pick": view.last_pick,
        "cached": sel.cached_states().map(|(i, s)| format!("{i}={s:?}")).collect::<Vec<_>>(),
        "land_rings": stats.land_rings,
        "border_strips": stats.border_strips,
        "areas": stats.areas,
        "open_ms": (stats.open_ms * 10.0).round() / 10.0,
        "gpu_mb": {
            "meshes": stats.mesh_bytes as f64 / 1e6,
            "textures": stats.texture_bytes as f64 / 1e6,
            "target": stats.target_bytes as f64 / 1e6,
            "total": stats.gpu_bytes() as f64 / 1e6,
        },
        "fps": fps.map(|f| (f.0 * 10.0).round() / 10.0),
        "p95_ms": fps.map(|f| (f.1 * 10.0).round() / 10.0),
        "frames": stats.frames_ms.len(),
    })
    .to_string()
}

fn vp_of(world: &mut World) -> Viewport {
    let mut q = world.query_filtered::<&Window, With<PrimaryWindow>>();
    let window = q.iter(world).next().cloned();
    let view = world.resource::<GlobeView>();
    viewport(rect_of(view, window.as_ref()).0)
}

fn index_of(world: &mut World) -> Result<Arc<AreaIndex>, String> {
    world
        .resource_mut::<RegionIndex>()
        .get()
        .ok_or_else(|| "no area index".to_string())
}

fn parse_f(m: &clap::ArgMatches, name: &str) -> Result<f64, String> {
    m.get_one::<String>(name)
        .ok_or_else(|| format!("missing {name}"))?
        .parse()
        .map_err(|_| format!("{name}: not a number"))
}

fn add_command(app: &mut App) {
    use clap::{Arg, ArgAction, Command};
    let num =
        |n: &'static str, help: &'static str| Arg::new(n).allow_negative_numbers(true).help(help);
    app.console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("globe")
            .about("The region picker's globe (spec 4.7.4 R-3): show it, turn, zoom, pick and frame areas")
            .subcommand_required(true)
            .subcommand(
                Command::new("show")
                    .about("Show the globe (the window's left two thirds, or --rect) with the keys' focus")
                    .arg(Arg::new("rect").long("rect").help("LEFT,TOP,WIDTH,HEIGHT in logical px")),
            )
            .subcommand(Command::new("hide").about("Hide the globe (frees its GPU memory)"))
            .subcommand(
                Command::new("goto")
                    .about("Put the camera above LAT LON at ALT km (--fly: fly there)")
                    .arg(num("lat", "latitude").required(true))
                    .arg(num("lon", "longitude").required(true))
                    .arg(num("alt", "altitude km (default: as now)"))
                    .arg(Arg::new("fly").long("fly").action(ArgAction::SetTrue)),
            )
            .subcommand(
                Command::new("frame")
                    .about("Fly to frame an area or ready-made region (id from `globe areas`)")
                    .arg(Arg::new("id").required(true)),
            )
            .subcommand(
                Command::new("select")
                    .about("Choose an area as the dropdowns do (selects and frames it); `all`: none")
                    .arg(Arg::new("id").required(true)),
            )
            .subcommand(
                Command::new("pick")
                    .about("Click the globe at pixel X Y of its view, or --at LAT,LON")
                    .arg(num("x", "pixel x"))
                    .arg(num("y", "pixel y"))
                    .arg(Arg::new("at").long("at").allow_negative_numbers(true).help("LAT,LON")),
            )
            .subcommand(
                Command::new("cached")
                    .about("Set an area's cached state: none, partly[:SHARE], downloading:SHARE, downloaded, update")
                    .arg(Arg::new("id").required(true))
                    .arg(Arg::new("state").required(true)),
            )
            .subcommand(
                Command::new("zoom")
                    .about("Zoom by FACTOR (< 1 closer)")
                    .arg(num("factor", "factor").required(true)),
            )
            .subcommand(
                Command::new("turn")
                    .about("Turn as a drag of DX DY pixels")
                    .arg(num("dx", "pixels").required(true))
                    .arg(num("dy", "pixels").required(true)),
            )
            .subcommand(Command::new("tour").about(
                "Fly a tour: the Earth turning, down to the Black Forest, a Landkreis picked (the art project's video)",
            ))
            .subcommand(Command::new("areas").about("List the area index's ids and names"))
            .subcommand(Command::new("info").about("The camera, the selection, the GPU memory and the frame rate as JSON")),
        |world, m| {
            let (sub, a) = m.subcommand().ok_or("globe: which?")?;
            match sub {
                "show" => {
                    let rect = match a.get_one::<String>("rect") {
                        Some(s) => {
                            let v: Vec<f32> = s
                                .split(',')
                                .map(|x| x.trim().parse::<f32>())
                                .collect::<Result<_, _>>()
                                .map_err(|_| "rect: four numbers")?;
                            if v.len() != 4 {
                                return Err("rect: LEFT,TOP,WIDTH,HEIGHT".into());
                            }
                            Some([v[0], v[1], v[2], v[3]])
                        }
                        None => None,
                    };
                    let mut view = world.resource_mut::<GlobeView>();
                    view.shown = true;
                    view.keys = true;
                    view.rect = rect;
                    Ok("globe shown".into())
                }
                "hide" => {
                    let mut view = world.resource_mut::<GlobeView>();
                    view.shown = false;
                    view.keys = false;
                    Ok("globe hidden".into())
                }
                "goto" => {
                    let (lat, lon) = (parse_f(a, "lat")?, parse_f(a, "lon")?);
                    let mut view = world.resource_mut::<GlobeView>();
                    let alt = parse_f(a, "alt").unwrap_or(view.globe.camera.altitude_km);
                    let to = GlobeCamera::new(lat, lon, alt);
                    if a.get_flag("fly") {
                        view.globe.fly_to(to);
                    } else {
                        view.globe.jump_to(to);
                    }
                    Ok(format!("globe at {:.3}, {:.3}, {:.0} km", to.lat, to.lon, to.altitude_km))
                }
                "frame" => {
                    let id = a.get_one::<String>("id").cloned().unwrap_or_default();
                    let idx = index_of(world)?;
                    let s = Selectable::find(&idx, &id).ok_or_else(|| format!("no area {id}"))?;
                    let name = s.name();
                    world.resource_mut::<RegionSelect>().request_frame(&id);
                    Ok(format!("framing {name}"))
                }
                "select" => {
                    let id = a.get_one::<String>("id").cloned().unwrap_or_default();
                    if id == "all" {
                        world.resource_mut::<RegionSelect>().choose(None);
                        return Ok("selection: all".into());
                    }
                    let idx = index_of(world)?;
                    let s = Selectable::find(&idx, &id).ok_or_else(|| format!("no area {id}"))?;
                    let name = s.name();
                    world.resource_mut::<RegionSelect>().choose(Some(&id));
                    Ok(format!("selected {name}"))
                }
                "pick" => {
                    let idx = index_of(world)?;
                    let vp = vp_of(world);
                    let at = match a.get_one::<String>("at") {
                        Some(s) => {
                            let (la, lo) = s.split_once(',').ok_or("--at LAT,LON")?;
                            let (la, lo): (f64, f64) = (
                                la.trim().parse().map_err(|_| "lat")?,
                                lo.trim().parse().map_err(|_| "lon")?,
                            );
                            let cam = world.resource::<GlobeView>().globe.camera;
                            cam.project(vp, la, lo).ok_or("that point is beyond the horizon")?
                        }
                        None => [parse_f(a, "x")?, parse_f(a, "y")?],
                    };
                    let mut view = world.resource::<GlobeView>().clone();
                    if view.purpose == GlobePurpose::StartPoint {
                        let (lat, lon) = view
                            .globe
                            .camera
                            .pick(vp, at[0], at[1])
                            .ok_or("that pixel is space")?;
                        world.resource_mut::<GlobeView>().picks.push((lat, lon));
                        return Ok(format!("picked a start point at {lat:.5}, {lon:.5}"));
                    }
                    let mut sel = world.resource::<RegionSelect>().clone();
                    apply_pick(&idx, &mut view, &mut sel, at, vp);
                    let said = view.last_pick.clone().unwrap_or_else(|| "space".into());
                    *world.resource_mut::<GlobeView>() = view;
                    *world.resource_mut::<RegionSelect>() = sel;
                    Ok(format!("picked {said}"))
                }
                "cached" => {
                    let id = a.get_one::<String>("id").cloned().unwrap_or_default();
                    let state = CachedState::parse(a.get_one::<String>("state").map_or("", |s| s))?;
                    let idx = index_of(world)?;
                    Selectable::find(&idx, &id).ok_or_else(|| format!("no area {id}"))?;
                    world.resource_mut::<RegionSelect>().set_cached(&id, state);
                    Ok(format!("{id}: {state:?}"))
                }
                "zoom" => {
                    let f = parse_f(a, "factor")?;
                    let mut view = world.resource_mut::<GlobeView>();
                    view.globe.take_over().zoom(f);
                    Ok(format!("globe at {:.0} km", view.globe.camera.altitude_km))
                }
                "turn" => {
                    let (dx, dy) = (parse_f(a, "dx")?, parse_f(a, "dy")?);
                    let vp = vp_of(world);
                    let mut view = world.resource_mut::<GlobeView>();
                    view.globe.take_over().drag(vp, dx, dy);
                    let c = view.globe.camera;
                    Ok(format!("globe at {:.3}, {:.3}", c.lat, c.lon))
                }
                "tour" => {
                    let idx = index_of(world)?;
                    let district = idx
                        .areas
                        .iter()
                        .find(|a| a.name == "Landkreis Rastatt")
                        .or_else(|| idx.areas.iter().max_by_key(|a| a.level))
                        .map(|a| (a.id.clone(), view::anchor(&a.outline)));
                    let mut steps: VecDeque<TourStep> = VecDeque::new();
                    for k in 0..4 {
                        steps.push_back(TourStep::Fly(GlobeCamera::new(
                            25.0,
                            -100.0 + 50.0 * f64::from(k),
                            ocw_client::globe::camera::WHOLE_EARTH_KM,
                        )));
                    }
                    steps.push_back(TourStep::Fly(GlobeCamera::new(47.0, 9.0, 4000.0)));
                    steps.push_back(TourStep::Wait(0.5));
                    steps.push_back(TourStep::Frame("black-forest".into()));
                    steps.push_back(TourStep::Wait(0.8));
                    if let Some((id, Some((lat, lon)))) = district {
                        steps.push_back(TourStep::Frame(id));
                        steps.push_back(TourStep::Wait(0.5));
                        steps.push_back(TourStep::PickAt(lat, lon));
                        steps.push_back(TourStep::Wait(1.0));
                    }
                    steps.push_back(TourStep::Choose("DE-BW".into()));
                    steps.push_back(TourStep::Wait(1.0));
                    let mut view = world.resource_mut::<GlobeView>();
                    view.shown = true;
                    view.globe.jump_to(GlobeCamera::new(20.0, -150.0, 20_000.0));
                    let n = steps.len();
                    *world.resource_mut::<Tour>() = Tour { steps, wait: 0.0 };
                    Ok(format!("globe tour: {n} steps"))
                }
                "areas" => {
                    let idx = index_of(world)?;
                    let mut lines: Vec<String> = idx
                        .areas
                        .iter()
                        .map(|a| format!("{} – {} (level {})", a.id, a.display_name(), a.level))
                        .collect();
                    lines.extend(
                        idx.ready_made
                            .iter()
                            .map(|r| format!("{} – {} (ready-made)", r.id, r.display_name())),
                    );
                    Ok(lines.join("\n"))
                }
                "info" => Ok(format!("globe: {}", info_json(world))),
                other => Err(format!("globe: unknown {other}")),
            }
        },
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_render::console::ConsoleCorePlugin;

    #[test]
    fn the_offline_area_hint_never_offers_to_start_a_ride() {
        for draws in [true, false] {
            let t = area_bar(draws);
            assert!(!t.contains("start a ride"), "{t}");
            assert!(t.contains("block"), "{t}");
        }
        assert!(area_bar(true).starts_with("Drag to draw"));
        assert!(area_bar(false).starts_with("Drag to turn"));
    }

    /// Spec 14I stage 2, through the glue of the desktop's OpenXR mode:
    /// the controllers' aim pose (tracking space) through the rig into
    /// `VrSession::aim`, the shared laser pointer on the menu's panel, the
    /// globe's seam. Pointing at the globe the right stick's y zooms; the
    /// trigger grabs and turns it; a short pull picks the point under the
    /// dot (not the crosshair); the ride's stick rests throughout.
    #[test]
    fn the_laser_pointer_grabs_turns_zooms_and_picks_on_the_globe() {
        use ocw_render::menu::{MenuPointer, MenuView};
        use ocw_render::vr::VrSession;
        use ocw_render::vr::pointer::{self as laser, VrPanel, VrPointer, VrPointerGlobe};
        use ocw_xr::controllers::{ControllerState, Input, InputValue};
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::input::InputPlugin))
            .insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
                std::time::Duration::from_millis(50),
            ))
            .init_resource::<VrSession>()
            .init_resource::<MenuPointer>()
            .insert_resource(MenuView {
                open: true,
                ..default()
            });
        ocw_render::vr::controllers::plugin(&mut app);
        laser::plugin(&mut app);
        input_plugin(&mut app);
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
        let panel = ocw_xr::pointer::menu_panel_pose(Vec3::new(0.0, 1.5, 0.0), 0.0);
        let t = Transform::from_translation(panel.position).with_rotation(panel.orientation);
        app.world_mut().spawn((
            VrPanel::menu(),
            t,
            GlobalTransform::from(t),
            Visibility::Visible,
        ));
        // The globe's picture: the panel picture's left 853 px.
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
        // The rig: the tracking space 2 m behind the world's origin.
        let anchor = ocw_xr::Pose::from_position(Vec3::new(0.0, 0.0, 2.0));
        let frame = |app: &mut App, at: [f32; 2], trigger: f32, stick: [f32; 2]| {
            let p = VrPanel::menu();
            let to = panel.transform_point(Vec3::new(
                (at[0] / p.px.x - 0.5) * p.size_m.x,
                (0.5 - at[1] / p.px.y) * p.size_m.y,
                0.0,
            ));
            let hand = Vec3::new(0.2, 1.0, -0.3);
            // The aim pose in the tracking space (the rig takes it back).
            let aim = anchor.inverse().mul(&ocw_xr::Pose::new(
                Quat::from_rotation_arc(Vec3::NEG_Z, (to - hand).normalize()),
                hand,
            ));
            let mut c = ControllerState::at_rest(true);
            c.set(Input::RightTrigger, InputValue::Value(trigger));
            c.set(Input::RightStick, InputValue::Stick(stick));
            c.aim = [None, Some(aim)];
            let mut vr = app.world_mut().resource_mut::<VrSession>();
            vr.controllers = Some(c);
            vr.aim = laser::aim_rays(c.aim, |p| anchor.mul(p));
            app.update();
        };
        let cam = |app: &App| app.world().resource::<GlobeView>().globe.camera;
        let steer = |app: &mut App| {
            let mut q = app
                .world_mut()
                .query_filtered::<&Gamepad, With<ocw_render::vr::controllers::VrPad>>();
            q.iter(app.world())
                .next()
                .map_or(0.0, |p| p.get(GamepadAxis::LeftStickX).unwrap_or(0.0))
        };
        for _ in 0..3 {
            frame(&mut app, [426.0, 360.0], 0.0, [0.0; 2]);
        }
        let ptr = app.world().resource::<VrPointer>();
        assert!(ptr.globe.is_some(), "{}", ptr.line());
        assert!(app.world().resource::<VrSession>().globe_open);
        // The right stick up while pointing at the globe: zoom in.
        let at = cam(&app).altitude_km;
        for _ in 0..10 {
            frame(&mut app, [426.0, 360.0], 0.0, [0.0, 0.9]);
        }
        let closer = cam(&app).altitude_km;
        assert!(closer < at * 0.8, "{at} → {closer}");
        assert_eq!(steer(&mut app), 0.0, "no steering");
        // Grab and turn: the trigger held while the dot moves right.
        let before = cam(&app);
        frame(&mut app, [426.0, 360.0], 1.0, [0.0; 2]);
        for k in 1..=10 {
            frame(&mut app, [426.0 + 15.0 * k as f32, 360.0], 1.0, [0.0; 2]);
        }
        frame(&mut app, [576.0, 360.0], 0.0, [0.0; 2]);
        frame(&mut app, [576.0, 360.0], 0.0, [0.0; 2]);
        let turned = cam(&app);
        assert!(
            (turned.lon - before.lon).abs() > 0.2,
            "{before:?} → {turned:?}"
        );
        assert!(
            app.world().resource::<GlobeView>().picks.is_empty(),
            "a drag picks nothing"
        );
        // A short pull at (300, 300): the point under the dot.
        let vp = Viewport::new(853.0, 720.0);
        let want = cam(&app).pick(vp, 300.0, 300.0).expect("on the Earth");
        let centre = cam(&app).pick(vp, 426.5, 360.0).expect("on the Earth");
        frame(&mut app, [300.0, 300.0], 0.0, [0.0; 2]);
        frame(&mut app, [300.0, 300.0], 1.0, [0.0; 2]);
        frame(&mut app, [300.0, 300.0], 0.0, [0.0; 2]);
        frame(&mut app, [300.0, 300.0], 0.0, [0.0; 2]);
        let v = app.world().resource::<GlobeView>();
        assert_eq!(v.picks.len(), 1, "{:?}", v.picks);
        let got = v.picks[0];
        assert!(
            (got.0 - want.0).abs() < 1e-3 && (got.1 - want.1).abs() < 1e-3,
            "{got:?} vs {want:?}"
        );
        assert!((got.0 - centre.0).abs() + (got.1 - centre.1).abs() > 0.1);
        assert!(!v.pad_pointer, "no crosshair for the pointer's pick");
        assert_eq!(steer(&mut app), 0.0);
    }

    fn app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, ConsoleCorePlugin))
            .insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
                std::time::Duration::from_millis(50),
            ));
        crate::region_select::init(&mut app);
        app.init_resource::<GlobeView>()
            .init_resource::<GlobeStats>()
            .init_resource::<Tour>()
            .add_systems(Update, (follow_selection, tour, fly).chain());
        add_command(&mut app);
        app.update();
        app
    }

    fn run(app: &mut App, line: &str) -> String {
        app.world_mut().resource_mut::<ConsoleState>().queue(line);
        app.update();
        app.world()
            .resource::<ConsoleState>()
            .log()
            .last()
            .cloned()
            .unwrap_or_default()
    }

    /// Spec 4.7.4 *globe ↔ dropdowns in sync*: a pick on the globe at two
    /// zoom levels sets the selection (the dropdowns follow it) to the
    /// right area; a dropdown's choice selects and frames its area.
    #[test]
    fn globe_and_dropdowns_stay_in_sync() {
        let mut app = app();
        run(&mut app, "globe show --rect 0,0,853,720");
        // Zoomed out: a click in the Black Forest picks Germany.
        run(&mut app, "globe goto 48 8 12000");
        let said = run(&mut app, "globe pick --at 48.45,8.2");
        assert!(said.contains("(DE)"), "{said}");
        let sel = app.world().resource::<RegionSelect>().clone();
        assert_eq!(sel.current(), Some("DE"));
        assert_eq!(sel.source(), ocw_client::region_selection::Source::Globe);
        // Zoomed in over Rastatt: the Landkreis.
        run(&mut app, "globe goto 48.8 8.25 120");
        let said = run(&mut app, "globe pick 426 300");
        assert!(said.contains("Landkreis Rastatt"), "{said}");
        // Outside the built areas: nothing, "Not built yet".
        run(&mut app, "globe goto 48.86 2.35 500");
        run(&mut app, "globe pick 426 360");
        let sel = app.world().resource::<RegionSelect>().clone();
        assert_eq!(sel.notice(), Some("Not built yet"));
        assert!(index_name(&mut app, sel.current().unwrap()).contains("Rastatt"));
        // A dropdown's choice: selected, and the camera flies to frame it.
        app.world_mut()
            .resource_mut::<RegionSelect>()
            .choose(Some("LI"));
        app.update();
        assert!(app.world().resource::<GlobeView>().globe.flight.is_some());
        for _ in 0..400 {
            app.update();
            if app.world().resource::<GlobeView>().globe.flight.is_none() {
                break;
            }
        }
        let c = app.world().resource::<GlobeView>().globe.camera;
        assert!(
            (c.lat - 47.15).abs() < 0.3 && (c.lon - 9.55).abs() < 0.3,
            "{c:?}"
        );
        assert!(c.altitude_km < 150.0, "{c:?}");
    }

    fn index_name(app: &mut App, id: &str) -> String {
        let idx = app.world_mut().resource_mut::<RegionIndex>().get().unwrap();
        idx.area(id).unwrap().display_name()
    }

    #[test]
    fn console_sets_cached_states_and_reports() {
        let mut app = app();
        assert!(run(&mut app, "globe cached AD downloading:30").contains("Downloading"));
        assert!(run(&mut app, "globe cached nowhere downloaded").contains("no area"));
        let info = run(&mut app, "globe info");
        let json: serde_json::Value =
            serde_json::from_str(info.trim_start_matches("globe: ")).unwrap();
        assert_eq!(json["cached"][0], "AD=Downloading { share: 0.3 }");
        run(&mut app, "globe areas");
        let log = app.world().resource::<ConsoleState>().log().join("\n");
        assert!(log.contains("osm-r62388 – Landkreis Rastatt"), "{log}");
        assert!(run(&mut app, "globe select black-forest").starts_with("selected "));
    }
}
