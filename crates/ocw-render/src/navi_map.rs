//! The HUD's navigation map (spec §3.2 *Navigation map*): a bike
//! computer's map screen in the lower right corner, both apps.
//!
//! - **The device:** a rounded dark bezel; on top the screen's title with
//!   the place's clock and the lights of the gradient
//!   ([`crate::navi_unit::TopRow`], as on the bike computer in VR), under
//!   them the next-turn banner ("↱ 250 m Street name": the turn arrow, the
//!   distance, the street); below it the map screen, heading-up with the rider's arrow fixed in
//!   the lower third, the compass needle, the scale bar and the zoom.
//! - **The map:** land use as soft fills, water, buildings as small blocks
//!   close in, roads by class (main roads wider), the route bold (route
//!   rides: the route; free ride: the path chosen so far and ahead, the
//!   next junction's other exits thin), other riders as dots; day and
//!   night palettes by the light at the rider (`ocw_map::navi::Daylight`).
//! - **Drawing:** the map is rasterised on the CPU into tiles (crate
//!   `ocw-map`, tiny-skia) that are cached in a wrap-around ring texture
//!   per zoom level and look ([`ocw_map::ring::Ring`]); as the rider moves
//!   only the tiles coming in are drawn (a time budget per frame, nearest
//!   first). A UI material (`navi_map.wesl`) turns the north-up texture
//!   heading-up on the GPU every frame. A zoom or look change fills a
//!   second texture in the background and swaps when its visible tiles
//!   are there; the route layer is its own texture, redrawn when the
//!   route changes. Nothing is re-tessellated per frame.
//! - **Zoom:** auto (`ocw_map::navi::AutoZoom`: by speed, closer at
//!   junctions) or one of seven levels; key Z (`keys.map_zoom`) steps
//!   auto → 1 … 7 → auto, the console `hud.map.zoom`, the setting
//!   `display.map_zoom`. On / off: `hud.map`, setting `display.map` (on);
//!   key N (`keys.map`) cycles the navi's screens and hides it after the
//!   last ([`crate::navi_screens`], spec 3.2 H2); hidden with `hud off`
//!   and when the window has no room ([`fit_map`]; on a phone a smaller
//!   navi above the junction picker, [`fit_map_compact`]).
//! - **Place names:** the world packages' places (section `PLCE`) fill
//!   [`NaviMapLabels`] whenever the loaded packages change
//!   (`ocw_map::labels::labels_of`); `ocw_map::labels::navi_labels` picks
//!   the names for the zoom (cities and towns always, villages and hamlets
//!   closer in; peaks "▲ name 3715 m" and passes ")( name 2055 m" of
//!   section `LMRK` from 6.5 m per point, a pass the route crosses at
//!   every zoom), decluttered with the studio map's pass and its hysteresis,
//!   clear of the compass, scale, zoom and the rider's arrow. They are UI
//!   text over the map (a few nodes moved per frame, no tile is redrawn),
//!   so they stay upright as the map turns, with a halo in the day or
//!   night colours.

use std::sync::Arc;

use bevy::asset::{AssetPath, RenderAssetUsages, embedded_asset, embedded_path};
use bevy::image::{ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
use bevy::platform::time::Instant;
use bevy::prelude::*;
use bevy::render::render_resource::{
    AsBindGroup, Extent3d, ShaderType, TextureDimension, TextureFormat,
};
use bevy::shader::ShaderRef;
use ocw_map::labels::{
    PlaceLabel, labels_of, navi_label_font, navi_labels_with, navi_marks, route_crosses,
};
use ocw_map::navi::{
    AutoZoom, Banner, Daylight, RouteLines, ZOOM_LEVELS, ZoomMode, banner, ease_zoom, track_line,
};
use ocw_map::raster::{
    MapLine, TILE_PX, TileSpec, compass, render_base_tile, render_line_tile, rider_arrow,
    turn_arrow,
};
use ocw_map::ring::{Ring, slots_for};
use ocw_map::source::{MapSource, SourcePackage};
pub use ocw_map::style::Shade;
use ocw_map::style::{Palette, scale_bar};
use ocw_map::view::{NaviView, bearing, smooth_heading};

use crate::RideView;
use crate::hud::{HudPanel, LookAhead, ShowHud, Units};
use crate::navi_unit;
use crate::safe_area::SafeArea;
use crate::texture_patch::{TexturePatch, TexturePatchPlugin, TexturePatches};

pub struct NaviMapPlugin;

impl Plugin for NaviMapPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "navi_map.wesl");
        app.add_plugins(UiMaterialPlugin::<NaviMapMaterial>::default());
        if !app.is_plugin_added::<TexturePatchPlugin>() {
            app.add_plugins(TexturePatchPlugin);
        }
        add_logic(app);
        app.add_systems(Startup, (spawn_device, crate::navi_bar::spawn))
            .add_systems(
                Update,
                (
                    fit_device.in_set(MapFitSet),
                    crate::navi_screens::update_screens,
                    crate::navi_bar::draw,
                    crate::navi_screens::draw_screens,
                    crate::navi_screens::draw_top,
                    map_after_look_ahead(),
                )
                    .chain(),
            );
    }
}

/// `update_map` after the HUD's look-ahead of the same frame. The route
/// line is made once per path and choice: made with the look-ahead from
/// before, it ended at the next junction for up to 400 m.
fn map_after_look_ahead() -> bevy::ecs::schedule::ScheduleConfigs<bevy::ecs::system::ScheduleSystem>
{
    update_map.after(crate::hud::update_look_ahead)
}

/// The map's layout this frame (`fit_device`): the workout panel is
/// placed after it, clear of the map (spec 3.2 Q1).
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct MapFitSet;

/// The resources and the settings' side, without the drawing (headless
/// tests with `MinimalPlugins`).
pub fn add_logic(app: &mut App) {
    app.init_resource::<ShowMap>()
        .init_resource::<TexturePatches>()
        .init_resource::<MapZoom>()
        .init_resource::<NaviMapLabels>()
        .init_resource::<NaviMapInfo>()
        .init_resource::<NaviMapFrame>()
        .init_resource::<MapViewer>()
        .init_resource::<MapAvoidRects>();
    crate::navi_screens::add(app);
}

/// The layout system alone with a bare device, for headless tests (no
/// images, no drawing).
pub fn add_fit(app: &mut App) {
    app.add_systems(Startup, |mut commands: Commands| {
        commands.spawn((Node::default(), Device));
    });
    app.add_systems(Update, fit_device.in_set(MapFitSet));
}

/// Whether the navigation map is shown (console `hud.map`, key N,
/// setting `display.map`; on by default).
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShowMap(pub bool);

impl Default for ShowMap {
    fn default() -> Self {
        Self(true)
    }
}

/// The map's zoom (console `hud.map.zoom`, key Z, setting
/// `display.map_zoom`).
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MapZoom(pub ZoomMode);

/// The place names the map draws: the loaded packages' places (section
/// `PLCE`), refreshed when they change; empty for packages without it.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct NaviMapLabels(pub Vec<PlaceLabel>);

/// What the map shows now – for the tests, the console and the browser
/// page (`window.ocw.hudMap()`: the Devices panel steps above it).
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct NaviMapInfo {
    /// The device on the window (logical px: left, top, width, height);
    /// `None`: hidden.
    pub rect: Option<[f32; 4]>,
    /// The hidden navi's tab on a touch screen (window px, as `rect`):
    /// a tap on it shows the navi again (spec 3.2 H2).
    pub tab: Option<[f32; 4]>,
    /// The slim bar in the navi's place (an upright phone whose junction
    /// picker takes the navi's room; `rect` is `None` then).
    pub bar: Option<NaviBar>,
    /// The banner as text ("↱ 250 m Street name").
    pub banner: String,
    /// The zoom: the level shown (1 … 7) and whether auto.
    pub level: usize,
    pub auto: bool,
    pub shade: Shade,
    /// Map tiles drawn so far (the cost, for the fps measurement).
    pub tiles_drawn: u64,
    /// The map screen's size (UI px).
    pub map: [f32; 2],
    /// Unicorn flight: north-up, centred on the unicorn (spec 3.2 Q7).
    pub flight: bool,
    /// The point the map is drawn round (package metres, x z): the rider
    /// or the unicorn.
    pub centre: [f64; 2],
    /// The length of the route line drawn ahead of the rider (m).
    pub route_ahead_m: f64,
    /// The tallest a field screen may grow in the navi's column (UI px;
    /// the Status screen with the damage widget).
    pub max_h: f32,
    /// The widest a field screen may grow to the left (UI px; the Status
    /// screen).
    pub max_w: f32,
}

/// A second screen that draws this map (the bike computer in VR, spec 3.2
/// *VR (H4)*): it needs the ring textures for a map of this size, also
/// while the navi itself is hidden.
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq)]
pub struct MapViewer {
    /// The other screen's map (map points); `None`: no other screen.
    pub size: Option<[f32; 2]>,
    /// The texels per map point × 4 it wants (4 to 6).
    pub density4: u32,
}

/// The map as drawn this frame, for a second screen ([`MapViewer`]): the
/// ring textures and where they are, the pose, the look.
#[derive(Resource, Debug, Clone, Default)]
pub struct NaviMapFrame {
    pub base: Handle<Image>,
    pub route: Handle<Image>,
    /// Changes when the textures' content does.
    pub rev: u64,
    /// The rider (or unicorn) and the map's up; the arrow's bearing (rad).
    pub at: [f64; 2],
    pub heading: f64,
    pub arrow: f64,
    pub anchor_uv: [f32; 2],
    pub m_per_px: f64,
    pub shade: Shade,
    /// The ring: metres per texel, its side (texels) and the window of
    /// tiles it holds (absolute texels: min, max; `None`: empty yet).
    pub m_per_texel: f64,
    pub ring_texels: f64,
    pub window: Option<([f64; 2], [f64; 2])>,
    /// The passes the route crosses (indices into [`NaviMapLabels`]).
    pub crossed: std::collections::BTreeSet<usize>,
}

impl NaviMapFrame {
    /// The material's uniform that draws the ring textures in `view`.
    pub fn params(&self, view: &NaviView) -> NaviMapParams {
        let mt = self.m_per_texel.max(1e-6);
        let (ax, ay) = view.texel_axes(mt);
        let ring = self.ring_texels.max(1.0);
        let rt = [view.rider[0] / mt, view.rider[1] / mt];
        let (lo, hi) = self.window.unwrap_or((rt, rt));
        let g = Palette::of(self.shade).ground;
        let ground = Color::srgb_u8(g[0], g[1], g[2]).to_linear();
        NaviMapParams {
            ring: Vec4::new(
                rt[0].rem_euclid(ring) as f32,
                rt[1].rem_euclid(ring) as f32,
                ring as f32,
                1.0,
            ),
            axes: Vec4::new(ax[0] as f32, ax[1] as f32, ay[0] as f32, ay[1] as f32),
            anchor: Vec4::new(
                view.anchor_uv[0],
                view.anchor_uv[1],
                (lo[0] - rt[0]) as f32,
                (lo[1] - rt[1]) as f32,
            ),
            window: Vec4::new((hi[0] - rt[0]) as f32, (hi[1] - rt[1]) as f32, 0.0, 0.0),
            ground: Vec4::new(ground.red, ground.green, ground.blue, 1.0),
        }
    }
}

/// The slim bar's place ([`crate::navi_bar`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NaviBar {
    /// On the window (logical px: left, top, width, height).
    pub screen: [f32; 4],
    pub fit: crate::navi_bar::BarFit,
}

/// Marks a HUD node the map keeps clear of (the top panel, the top-right
/// column, the event panel, the touch chevrons). The workout panel is not
/// one: it keeps clear of the map instead (spec 3.2 Q1).
#[derive(Component, Debug, Clone, Copy, Default)]
pub struct MapAvoid;

/// The rectangles (UI px) of the visible [`MapAvoid`] nodes last frame.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct MapAvoidRects(pub Vec<Rect>);

// ---------------------------------------------------------------------
// Layout (pure)
// ---------------------------------------------------------------------

/// The device's margins from the window's right and bottom edges (UI px;
/// the version label stays visible under it).
pub const RIGHT_PX: f32 = 12.0;
pub const BOTTOM_PX: f32 = 24.0;
/// The bezel: padding and border (UI px), the banner's height and the gap
/// to the screen.
pub const BEZEL_PAD: f32 = 5.0;
pub const BEZEL_BORDER: f32 = 2.0;
pub const BANNER_H: f32 = 44.0;
pub const BANNER_GAP: f32 = 4.0;
/// The map screen's preferred and least width (UI px); its height is
/// [`MAP_ASPECT`] × the width (a portrait screen, as on a bike computer),
/// a little less in a short column ([`map_height`]).
pub const MAP_W: f32 = 240.0;
pub const MAP_MIN_W: f32 = 120.0;
pub const MAP_ASPECT: f32 = 1.1;
/// Room kept to the other HUD elements (UI px).
pub const GAP_PX: f32 = 8.0;

/// The hidden navi's tab on a touch screen (UI px): without it a rider
/// without keys could not get the navi back.
pub const TAB: Vec2 = Vec2::new(64.0, 34.0);

/// Where the device goes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MapFit {
    /// The device's box (UI px).
    pub rect: Rect,
    /// The map screen's size (UI px).
    pub map: Vec2,
    /// The tallest screen the column has room for (UI px).
    pub max_h: f32,
    /// The widest a field screen may grow to the left (UI px; the Status
    /// screen).
    pub max_w: f32,
}

/// The top row and the gap under it.
const TOP_ROW: f32 = crate::navi_screens::TOP_H + BANNER_GAP;

/// The device's extra width and height around the map screen: the bezel,
/// the top row and the banner.
pub fn bezel_extra() -> Vec2 {
    let side = 2.0 * (BEZEL_PAD + BEZEL_BORDER);
    Vec2::new(side, side + TOP_ROW + BANNER_H + BANNER_GAP)
}

/// The height of a map screen `w` wide with `room` for it: [`MAP_ASPECT`] ×
/// the width, or up to the top row's height less where the column is short
/// – the navi shows wherever it did without that row, as wide. `None`: no
/// room.
fn map_height(w: f32, room: f32) -> Option<f32> {
    let full = (w * MAP_ASPECT).floor();
    (room >= full - TOP_ROW).then(|| full.min(room.floor()))
}

/// Where the boxes of `above` end over the column from `left` to `right`
/// (UI px, with the gap).
pub(crate) fn top_limit(above: &[Rect], left: f32, right: f32, bottom: f32) -> f32 {
    above
        .iter()
        .filter(|r| r.max.x + GAP_PX > left && r.min.x < right && r.min.y < bottom)
        .map(|r| r.max.y + GAP_PX)
        .fold(0.0f32, f32::max)
}

/// The widest screen from the map's width `w` up to `most` whose column
/// has no lower box above it than the map's: a field screen grown to the
/// left keeps the map's whole height ([`MapFit::max_h`]).
fn widest(above: &[Rect], right: f32, bottom: f32, w: f32, most: f32) -> f32 {
    let limit = |w: f32| top_limit(above, right - w - bezel_extra().x, right, bottom);
    let own = limit(w);
    let mut best = w;
    while best + 2.0 <= most && limit(best + 2.0) <= own {
        best += 2.0;
    }
    best
}

/// Fits the device into the lower right corner of a window of `window`
/// UI px (the window's logical size over the HUD scale): right of the
/// junction fan (`fan`, always kept free) and of the elevation profile
/// (`left_column`: its box) and below every box of `above` that shares
/// its column (top panel, top-right column, event panel, touch chevrons).
/// The workout panel no longer shares the corner (spec 3.2 Q1: it moved
/// to the left column, [`crate::workout::fit_workout`]). `None`: no room
/// for the least map (hidden).
pub fn fit_map(
    window: Vec2,
    fan: Rect,
    left_column: Option<Rect>,
    above: &[Rect],
) -> Option<MapFit> {
    let extra = bezel_extra();
    let right = window.x - RIGHT_PX;
    let mut left_limit = fan.max.x + GAP_PX;
    if let Some(l) = left_column {
        left_limit = left_limit.max(l.max.x + GAP_PX);
    }
    let bottom = window.y - BOTTOM_PX;
    // The widest map whose column is clear of the boxes above (a box
    // that no longer shares a narrower column stops counting).
    let room_w = (right - left_limit - extra.x).floor();
    let mut w = room_w.min(MAP_W);
    while w >= MAP_MIN_W {
        let left = right - w - extra.x;
        let top_limit = top_limit(above, left, right, bottom);
        if let Some(h) = map_height(w, bottom - top_limit - extra.y) {
            let size = Vec2::new(w, h) + extra;
            let min = Vec2::new(right - size.x, bottom - size.y);
            return Some(MapFit {
                rect: Rect::from_corners(min, min + size),
                map: Vec2::new(w, h),
                max_h: (bottom - top_limit - extra.y).floor(),
                max_w: widest(above, right, bottom, w, room_w),
            });
        }
        w -= 2.0;
    }
    None
}

/// The navi's share of a phone's width at most (the compact HUD; spec 3.2
/// H2: a smaller navi there – it stays off the road in the middle).
pub const COMPACT_SHARE: f32 = 0.345;
/// The map screen's preferred width on a phone (UI px), and the Status
/// screen's most.
pub const MAP_W_COMPACT: f32 = 156.0;
pub const STATUS_W_COMPACT: f32 = 200.0;

/// [`fit_map`] on a phone (the compact HUD): a smaller navi, and where
/// the junction picker's column leaves no room beside it, above the
/// picker on the right (the picker's box is kept free; the elevation
/// profile and the boxes of `above` too).
pub fn fit_map_compact(
    window: Vec2,
    fan: Rect,
    left_column: Option<Rect>,
    above: &[Rect],
) -> Option<MapFit> {
    let extra = bezel_extra();
    let right = window.x - RIGHT_PX;
    let bottom = (window.y - BOTTOM_PX).min(fan.min.y - GAP_PX);
    let mut left_limit = GAP_PX;
    if let Some(l) = left_column
        && l.min.y < bottom
    {
        left_limit = left_limit.max(l.max.x + GAP_PX);
    }
    let room_w = (right - left_limit - extra.x).floor();
    let mut w = room_w
        .min(MAP_W_COMPACT)
        .min((window.x * COMPACT_SHARE - RIGHT_PX - extra.x).floor());
    while w >= MAP_MIN_W {
        let left = right - w - extra.x;
        let top_limit = top_limit(above, left, right, bottom);
        if let Some(h) = map_height(w, bottom - top_limit - extra.y) {
            let size = Vec2::new(w, h) + extra;
            let min = Vec2::new(right - size.x, bottom - size.y);
            return Some(MapFit {
                rect: Rect::from_corners(min, min + size),
                map: Vec2::new(w, h),
                max_h: (bottom - top_limit - extra.y).floor(),
                max_w: widest(above, right, bottom, w, room_w.min(STATUS_W_COMPACT)),
            });
        }
        w -= 2.0;
    }
    None
}

/// The junction fan's box in UI px (`crate::junction::fan_box`: right of
/// the elevation profile's box `left` where the bottom centre would
/// cover it).
pub fn fan_rect(window: Vec2, left: Option<Rect>) -> Rect {
    crate::junction::fan_box(window, left)
}

// ---------------------------------------------------------------------
// The material
// ---------------------------------------------------------------------

/// Uniform of `navi_map.wesl`.
#[derive(Debug, Clone, Copy, PartialEq, Default, Reflect, ShaderType)]
pub struct NaviMapParams {
    pub ring: Vec4,
    pub axes: Vec4,
    pub anchor: Vec4,
    pub window: Vec4,
    pub ground: Vec4,
}

#[derive(Asset, TypePath, AsBindGroup, Debug, Clone)]
pub struct NaviMapMaterial {
    #[uniform(0)]
    pub params: NaviMapParams,
    #[texture(1)]
    #[sampler(2)]
    pub base: Handle<Image>,
    #[texture(3)]
    #[sampler(4)]
    pub route: Handle<Image>,
}

impl UiMaterial for NaviMapMaterial {
    fn fragment_shader() -> ShaderRef {
        ShaderRef::Path(
            AssetPath::from_path_buf(embedded_path!("navi_map.wesl")).with_source("embedded"),
        )
    }
}

/// An empty ring texture of `side` texels (sRGB, wrap-around, linear).
pub fn ring_image(side: u32) -> Image {
    // Only on the GPU and empty: its tiles come as patches ([`slot_patch`]).
    let mut img = Image::new_uninit(
        Extent3d {
            width: side,
            height: side,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD,
    );
    img.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
        address_mode_u: ImageAddressMode::Repeat,
        address_mode_v: ImageAddressMode::Repeat,
        mag_filter: ImageFilterMode::Linear,
        min_filter: ImageFilterMode::Linear,
        ..default()
    });
    img
}

fn icon_image(px: u32, rgba: Vec<u8>) -> Image {
    Image::new(
        Extent3d {
            width: px,
            height: px,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        rgba,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::default(),
    )
}

/// The rider's arrow and the compass needle for the bike computer in VR.
pub fn arrow_icon() -> Image {
    icon_image(ICON_PX, rider_arrow(ICON_PX, [255, 120, 30, 255]))
}

/// The banner's arrow for a turn of `deg` ([`navi_unit::turn_deg`]): bent
/// at the junction, round for a turn back.
pub fn turn_icon(deg: i32) -> Image {
    icon_image(ICON_PX, turn_arrow(f64::from(deg), ICON_PX, [255; 4]))
}

pub fn compass_icon() -> Image {
    icon_image(ICON_PX, compass(ICON_PX))
}

/// The patch that puts `tile` (`None`: nothing) into its slot of the
/// ring's texture: 64 KB instead of the whole ring (4 MB at 1024 px; spec
/// 11.4.2 *Upload pacing*).
pub fn slot_patch(
    image: AssetId<Image>,
    ring: &Ring,
    slot: usize,
    tile: Option<Vec<u8>>,
) -> TexturePatch {
    TexturePatch {
        image,
        at: ring.slot_origin(slot).into(),
        size: UVec2::splat(TILE_PX),
        data: tile.unwrap_or_else(|| vec![0; (TILE_PX * TILE_PX * 4) as usize]),
    }
}

// ---------------------------------------------------------------------
// The device's nodes
// ---------------------------------------------------------------------

#[derive(Component)]
struct Device;
#[derive(Component)]
struct BannerBox;
#[derive(Component)]
struct BannerIcon;
#[derive(Component)]
struct BannerDistance;
#[derive(Component)]
struct BannerStreet;
/// The hidden navi's tab ([`TAB`]).
#[derive(Component)]
struct NaviTab;

/// The map screen (the Map of the navi's screens; the field screens
/// show in [`crate::navi_screens::FieldsPanel`] in its place).
#[derive(Component)]
pub struct Screen;
#[derive(Component)]
struct RiderArrow;
#[derive(Component)]
struct Dot(usize);
#[derive(Component)]
struct Label(usize);
#[derive(Component)]
struct Compass;
#[derive(Component)]
struct ScaleBar;
#[derive(Component)]
struct ScaleText;
#[derive(Component)]
struct ZoomText;

/// The stacking of the map screen's children (`ZIndex` among siblings):
/// the other riders' dots, over them the place names, over those the
/// rider's arrow and the marks (compass, scale, zoom).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MapLayers {
    pub dots: i32,
    pub labels: i32,
    pub marks: i32,
}

pub const MAP_LAYERS: MapLayers = MapLayers {
    dots: 1,
    labels: 2,
    marks: 3,
};

const DOTS: usize = 16;
const LABELS: usize = 8;
const ARROW_PX: f32 = 30.0;
const ICON_PX: u32 = 64;
const COMPASS_PX: f32 = 24.0;
const BEZEL: Color = Color::srgb(0.09, 0.10, 0.11);
const BEZEL_EDGE: Color = Color::srgb(0.27, 0.29, 0.32);
/// The banner's arrow, its gaps, and the street's font and least font.
const TURN_PX: f32 = 36.0;
const TURN_GAP: f32 = 6.0;
const STREET_FONT: f32 = 12.5;
const STREET_FONT_MIN: f32 = 11.0;
/// The scale bar's longest length (UI px).
const SCALE_MAX_PX: f64 = 70.0;

fn spawn_device(
    mut commands: Commands,
    images: Option<ResMut<Assets<Image>>>,
    materials: Option<ResMut<Assets<NaviMapMaterial>>>,
) {
    let (Some(mut images), Some(mut materials)) = (images, materials) else {
        return;
    };
    let base = images.add(ring_image(TILE_PX));
    let route = images.add(ring_image(TILE_PX));
    let material = materials.add(NaviMapMaterial {
        params: NaviMapParams::default(),
        base,
        route,
    });
    let arrow = images.add(icon_image(
        ICON_PX,
        rider_arrow(ICON_PX, Palette::of(Shade::Day).rider_dot),
    ));
    let needle = images.add(icon_image(ICON_PX, compass(ICON_PX)));
    let turn = images.add(turn_icon(0));
    let text = |size: f32, c: Color| {
        (
            Text::new(""),
            TextFont {
                font_size: size.into(),
                ..default()
            },
            TextColor(c),
        )
    };
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                right: px(RIGHT_PX),
                bottom: px(BOTTOM_PX),
                padding: UiRect::all(px(BEZEL_PAD)),
                border: UiRect::all(px(BEZEL_BORDER)),
                border_radius: BorderRadius::all(px(14)),
                flex_direction: FlexDirection::Column,
                row_gap: px(BANNER_GAP),
                display: Display::None,
                ..default()
            },
            BackgroundColor(BEZEL),
            BorderColor::all(BEZEL_EDGE),
            Device,
            HudPanel,
            Pickable::IGNORE,
        ))
        .with_children(|d| {
            crate::navi_screens::spawn_top(d);
            d.spawn((
                Node {
                    height: px(BANNER_H),
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    column_gap: px(TURN_GAP),
                    padding: UiRect::axes(px(TURN_GAP), px(2)),
                    border_radius: BorderRadius::all(px(9)),
                    overflow: Overflow::clip(),
                    ..default()
                },
                BackgroundColor(navi_unit::TURN_DAY),
                BannerBox,
                Pickable::IGNORE,
            ))
            .with_children(|b| {
                b.spawn((
                    Node {
                        width: px(TURN_PX),
                        height: px(TURN_PX),
                        flex_shrink: 0.0,
                        ..default()
                    },
                    ImageNode::new(turn),
                    BannerIcon,
                ));
                // It takes the room beside the arrow and asks for none: a
                // long street never makes the device wider than its map.
                b.spawn(Node {
                    flex_direction: FlexDirection::Column,
                    overflow: Overflow::clip(),
                    width: px(0),
                    flex_grow: 1.0,
                    ..default()
                })
                .with_children(|c| {
                    c.spawn((text(19.0, Color::WHITE), BannerDistance));
                    c.spawn((
                        text(STREET_FONT, navi_unit::STREET),
                        TextLayout::no_wrap(),
                        BannerStreet,
                    ));
                });
            });
            d.spawn((
                Node {
                    width: px(MAP_W),
                    height: px(MAP_W * MAP_ASPECT),
                    border_radius: BorderRadius::all(px(9)),
                    overflow: Overflow::clip(),
                    ..default()
                },
                MaterialNode(material),
                Screen,
                Pickable::IGNORE,
            ))
            .with_children(|m| {
                for i in 0..DOTS {
                    m.spawn((
                        Node {
                            position_type: PositionType::Absolute,
                            width: px(10),
                            height: px(10),
                            border: UiRect::all(px(1.5)),
                            border_radius: BorderRadius::all(px(5)),
                            display: Display::None,
                            ..default()
                        },
                        BackgroundColor(Color::srgb(0.12, 0.55, 0.9)),
                        BorderColor::all(Color::WHITE),
                        ZIndex(MAP_LAYERS.dots),
                        Dot(i),
                    ));
                }
                // The rider's real place (spec 3.2.9): the circle, the dot.
                for dot in [false, true] {
                    m.spawn((
                        Node {
                            position_type: PositionType::Absolute,
                            border: UiRect::all(px(if dot { 2.5 } else { 1.0 })),
                            border_radius: BorderRadius::MAX,
                            display: Display::None,
                            ..default()
                        },
                        BackgroundColor(if dot {
                            crate::here::HERE_BLUE
                        } else {
                            crate::here::HERE_CIRCLE
                        }),
                        BorderColor::all(if dot {
                            Color::WHITE
                        } else {
                            crate::here::HERE_BLUE
                        }),
                        ZIndex(MAP_LAYERS.dots),
                        crate::here::HereMapPart(dot),
                    ));
                }
                // Over the other riders' dots, under the rider's arrow and
                // the map's marks (`MAP_LAYERS`).
                for i in 0..LABELS {
                    m.spawn((
                        Node {
                            position_type: PositionType::Absolute,
                            display: Display::None,
                            padding: UiRect::axes(px(ocw_map::labels::PILL_PAD_PX), px(0)),
                            border_radius: BorderRadius::all(px(5)),
                            ..default()
                        },
                        text(11.0, Color::srgb(0.15, 0.15, 0.18)),
                        TextLayout::new(Justify::Center, LineBreak::NoWrap),
                        // A translucent pill in the map's ground colour: a
                        // road or the route under the name does not cut it.
                        BackgroundColor(Color::srgba(0.93, 0.93, 0.89, 0.8)),
                        ZIndex(MAP_LAYERS.labels),
                        Label(i),
                    ));
                }
                m.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        width: px(ARROW_PX),
                        height: px(ARROW_PX),
                        ..default()
                    },
                    ImageNode::new(arrow),
                    ZIndex(MAP_LAYERS.marks),
                    RiderArrow,
                ));
                m.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        top: px(6),
                        right: px(6),
                        width: px(COMPASS_PX),
                        height: px(COMPASS_PX),
                        ..default()
                    },
                    ImageNode::new(needle),
                    ZIndex(MAP_LAYERS.marks),
                    Compass,
                ));
                m.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        left: px(8),
                        bottom: px(6),
                        flex_direction: FlexDirection::Column,
                        row_gap: px(1),
                        ..default()
                    },
                    ZIndex(MAP_LAYERS.marks),
                ))
                .with_children(|s| {
                    s.spawn((text(10.5, Color::srgb(0.1, 0.1, 0.12)), ScaleText));
                    s.spawn((
                        Node {
                            width: px(50),
                            height: px(4),
                            border: UiRect::all(px(1)),
                            ..default()
                        },
                        BackgroundColor(Color::srgb(0.1, 0.1, 0.12)),
                        BorderColor::all(Color::WHITE),
                        ScaleBar,
                    ));
                });
                m.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        right: px(7),
                        bottom: px(5),
                        padding: UiRect::axes(px(4), px(1)),
                        border_radius: BorderRadius::all(px(4)),
                        ..default()
                    },
                    ZIndex(MAP_LAYERS.marks),
                    BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.45)),
                ))
                .with_child((text(10.5, Color::WHITE), ZoomText));
            });
            // The field screens (spec 3.2 H2), in the map screen's place.
            crate::navi_screens::spawn_panel(d);
        });
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                right: px(RIGHT_PX),
                bottom: px(BOTTOM_PX),
                width: px(TAB.x),
                height: px(TAB.y),
                border: UiRect::all(px(BEZEL_BORDER)),
                border_radius: BorderRadius::all(px(10)),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                display: Display::None,
                ..default()
            },
            BackgroundColor(BEZEL.with_alpha(0.75)),
            BorderColor::all(BEZEL_EDGE),
            NaviTab,
            HudPanel,
            Pickable::IGNORE,
        ))
        .with_child((
            Text::new("NAVI"),
            TextFont {
                font_size: 13.0.into(),
                ..default()
            },
            TextColor(Color::srgb(0.86, 0.93, 0.89)),
        ));
}

/// The UI's area in UI px (logical size over the HUD scale; inside the
/// safe area, spec §3.2.3).
fn window_ui_px(window: &Window, ui_scale: f32, safe: Option<&SafeArea>) -> Vec2 {
    crate::safe_area::ui_area(window, safe).1 / ui_scale.max(0.1)
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)] // a Bevy system
fn fit_device(
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    ui_scale: Option<Res<UiScale>>,
    safe: Option<Res<SafeArea>>,
    avoid: Query<
        (
            &ComputedNode,
            &UiGlobalTransform,
            &InheritedVisibility,
            &Node,
        ),
        With<MapAvoid>,
    >,
    profile: Query<(&ComputedNode, &UiGlobalTransform, &Node), With<crate::hud::ProfilePanel>>,
    mut device: Query<
        (&mut Node, &ComputedNode),
        (
            With<Device>,
            Without<Screen>,
            Without<MapAvoid>,
            Without<crate::hud::ProfilePanel>,
        ),
    >,
    mut screen: Query<
        &mut Node,
        (
            With<Screen>,
            Without<Device>,
            Without<MapAvoid>,
            Without<crate::hud::ProfilePanel>,
        ),
    >,
    show: Res<ShowMap>,
    hud: Option<Res<ShowHud>>,
    view: Option<Res<RideView>>,
    mut info: ResMut<NaviMapInfo>,
    mut rects: ResMut<MapAvoidRects>,
    (layout, touch, keys, time, mut calm): (
        Option<Res<crate::hud_fit::HudLayout>>,
        Option<Res<crate::touch_hud::TouchHud>>,
        Option<Res<crate::hud::RideKeys>>,
        Res<Time>,
        Local<crate::navi_bar::Calm>,
    ),
    mut tab: Query<
        &mut Node,
        (
            With<NaviTab>,
            Without<Device>,
            Without<Screen>,
            Without<MapAvoid>,
            Without<crate::hud::ProfilePanel>,
        ),
    >,
) {
    let Ok(window) = windows.single() else {
        return;
    };
    let scale = ui_scale.map_or(1.0, |s| s.0);
    let win = window_ui_px(window, scale, safe.as_deref());
    // The UI's top left on the window (the safe area's insets).
    let off = crate::safe_area::ui_area(window, safe.as_deref()).0;
    let ui_rect = |c: &ComputedNode, t: &UiGlobalTransform| {
        let k = c.inverse_scale_factor();
        let centre = t.translation * k;
        let half = c.size() * k * 0.5;
        Rect::from_corners(centre - half, centre + half)
    };
    let shown = |n: &Node, c: &ComputedNode| n.display != Display::None && c.size().x > 0.0;
    // The profile query reads Node too: disjoint from the device's by
    // its marker.
    let above: Vec<Rect> = avoid
        .iter()
        .filter(|(c, _, v, n)| v.get() && shown(n, c))
        .map(|(c, t, _, _)| ui_rect(c, t))
        .collect();
    rects.set_if_neq(MapAvoidRects(above.clone()));
    let left = profile
        .iter()
        .find(|(c, _, n)| shown(n, c))
        .map(|(c, t, _)| ui_rect(c, t));
    let want =
        show.0 && hud.as_ref().is_none_or(|h| h.0) && view.as_deref().is_some_and(map_wanted);
    // A phone (the compact HUD): the smaller navi (spec 3.2 H2).
    let compact = layout.as_ref().is_some_and(|l| l.compact);
    let upright = layout.is_some_and(|l| l.narrow) && win.y > win.x;
    let mut bar = None;
    let fit = match view.as_deref().filter(|_| want) {
        None => None,
        Some(_) if !compact => fit_map(win, fan_rect(win, left), left, &above),
        Some(v) => {
            // With the exit keys over it, where a keyboard is in use (also
            // while they do not show: the navi keeps its place).
            let mut fan = fan_rect(win, left);
            fan.min.y -= crate::junction::hint_height(crate::junction::exit_keys(
                keys.as_deref(),
                touch.as_deref(),
            ));
            let fit = fit_map_compact(win, fan, left, &above);
            if fit.is_some() || !upright {
                fit
            } else if calm.step(
                v.junction.is_some(),
                || crate::navi_bar::picker_in_s(v),
                time.delta_secs_f64(),
            ) {
                bar = crate::navi_bar::fit_bar(win, fan, &above);
                None
            } else {
                // No picker: its place is free.
                fit_map_compact(win, Rect::from_corners(win, win), left, &above)
            }
        }
    };
    let bar = bar.map(|fit| NaviBar {
        screen: [
            fit.rect.min.x * scale + off.x,
            fit.rect.min.y * scale + off.y,
            fit.rect.width() * scale,
            fit.rect.height() * scale,
        ],
        fit,
    });
    if info.bar != bar {
        info.bar = bar;
    }
    // Hidden on a touch screen: its tab, where the navi's corner is.
    let tab_on = !show.0
        && hud.is_none_or(|h| h.0)
        && view.as_deref().is_some_and(map_wanted)
        && touch.is_some_and(|t| t.shown);
    let tab_bottom = if compact {
        (win.y - BOTTOM_PX).min(fan_rect(win, left).min.y - GAP_PX)
    } else {
        win.y - BOTTOM_PX
    };
    for mut n in &mut tab {
        let d = if tab_on { Display::Flex } else { Display::None };
        if n.display != d {
            n.display = d;
        }
        let b = px(win.y - tab_bottom);
        if n.bottom != b {
            n.bottom = b;
        }
    }
    let tab_rect = tab_on.then(|| {
        let min = Vec2::new(win.x - RIGHT_PX, tab_bottom) - TAB;
        [
            min.x * scale + off.x,
            min.y * scale + off.y,
            TAB.x * scale,
            TAB.y * scale,
        ]
    });
    if info.tab != tab_rect {
        info.tab = tab_rect;
    }
    let Ok((mut d, drawn)) = device.single_mut() else {
        return;
    };
    match fit {
        Some(f) => {
            if d.display != Display::Flex {
                d.display = Display::Flex;
            }
            let bottom = px(win.y - f.rect.max.y);
            if d.bottom != bottom {
                d.bottom = bottom;
            }
            if let Ok(mut s) = screen.single_mut() {
                let (w, h) = (px(f.map.x), px(f.map.y));
                if s.width != w || s.height != h {
                    s.width = w;
                    s.height = h;
                }
            }
            // The device as drawn: a field screen may be larger than the
            // map (the Status screen grows to the left and up).
            let drawn = drawn.size() * drawn.inverse_scale_factor();
            let size = f.rect.size().max(drawn);
            let min = f.rect.max - size;
            let r = [
                min.x * scale + off.x,
                min.y * scale + off.y,
                size.x * scale,
                size.y * scale,
            ];
            if info.rect != Some(r) {
                info.rect = Some(r);
            }
            if info.map != [f.map.x, f.map.y] {
                info.map = [f.map.x, f.map.y];
            }
            if info.max_h != f.max_h {
                info.max_h = f.max_h;
            }
            if info.max_w != f.max_w {
                info.max_w = f.max_w;
            }
        }
        None => {
            if d.display != Display::None {
                d.display = Display::None;
            }
            if info.rect.is_some() {
                info.rect = None;
            }
        }
    }
}

// ---------------------------------------------------------------------
// The cache and the frame's update
// ---------------------------------------------------------------------

/// What a ring texture holds.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Look {
    level: usize,
    shade: Shade,
    /// Texels per map point × 4 (1, 1.25, 1.5).
    density4: u32,
    n: i32,
    generation: u64,
}

impl Look {
    fn density(&self) -> f64 {
        f64::from(self.density4) / 4.0
    }

    fn m_per_texel(&self) -> f64 {
        ZOOM_LEVELS[self.level] / self.density()
    }
}

/// Draw a changed route on the compute pool. A full ring has at least
/// 4 × 4 slots. Keep smaller updates (usually a new row) on this thread.
/// The scoped jobs return in slot order before the map and turn banner
/// change together. No previous route can arrive in a later frame.
fn route_tiles(lines: &[MapLine], look: Look, keys: &[(i32, i32)]) -> Vec<Option<Vec<u8>>> {
    let draw = |&(ix, iz): &(i32, i32)| {
        let spec = TileSpec {
            ix,
            iz,
            m_per_texel: look.m_per_texel(),
            density: look.density(),
        };
        render_line_tile(lines, &spec)
    };
    #[cfg(not(target_arch = "wasm32"))]
    if keys.len() >= 16
        && let Some(pool) = bevy::tasks::ComputeTaskPool::try_get()
        && pool.thread_num() > 1
    {
        use bevy::tasks::ParallelSlice;
        return keys.par_chunk_map(pool, 1, |_, slot| draw(&slot[0]));
    }
    keys.iter().map(draw).collect()
}

struct Buffer {
    look: Look,
    ring: Ring,
    image: Handle<Image>,
}

type SourceKey = (usize, u64, u64);

#[derive(Default)]
struct Cache {
    source: Option<(Option<SourceKey>, Arc<MapSource>)>,
    generation: u64,
    front: Option<Buffer>,
    back: Option<Buffer>,
    route_ring: Option<Ring>,
    route_image: Option<Handle<Image>>,
    route_key: Option<(u64, i64, Shade)>,
    route_lines: Vec<MapLine>,
    route_dirty: bool,
    /// The slots of the route texture with something in them: only these
    /// are cleared (a new texture is empty).
    route_filled: Vec<bool>,
    zoom: AutoZoom,
    daylight: Daylight,
    heading: Option<f64>,
    /// The arrow's place (share of the map's height), eased between
    /// riding (0.7) and flight (0.5).
    anchor_v: Option<f32>,
    mpp: f64,
    turn_key: Option<i32>,
    arrow_shade: Option<Shade>,
    /// The place names shown last frame (indices into the labels): the
    /// hysteresis of their layout.
    labels_shown: std::collections::BTreeSet<u32>,
    /// The route's path (ahead and behind, home metres) and the passes it
    /// crosses (indices into the labels; spec 3.2 Q8).
    route_path: [Vec<[f64; 2]>; 2],
    route_passes: std::collections::BTreeSet<usize>,
}

/// The map tiles' time budget per frame (s); at least one tile is drawn
/// when one the map shows is missing.
const BUDGET_S: f64 = 0.0025;

/// The map's source of the world set; the roads of `before` are kept when
/// it was made from the same joined graph ([`MapSource::with_graph`]).
fn source_of(
    world: Option<&crate::package::PackageWorld>,
    before: Option<&MapSource>,
) -> (Option<SourceKey>, Arc<MapSource>) {
    match world {
        Some(w) => {
            let set = &w.set;
            let key = (
                Arc::as_ptr(set) as usize,
                set.generation(),
                set.tiles_version(),
            );
            let packages = set
                .members()
                .iter()
                .filter_map(|m| {
                    m.package().map(|p| SourcePackage {
                        pkg: p.clone(),
                        frame: m.frame,
                    })
                })
                .collect();
            let graph = set.graph_arc().cloned();
            (
                Some(key),
                Arc::new(MapSource::with_graph(packages, graph, before)),
            )
        }
        None => (None, Arc::new(MapSource::default())),
    }
}

/// Whether the map is shown for this view: with a local rider – riding,
/// and in Unicorn mode's flight too (spec 3.2 Q7, decided 2026-11-19:
/// "show the map centred on the unicorn"); not in the studio (no rider).
pub fn map_wanted(view: &RideView) -> bool {
    view.local().is_some()
}

/// Where the map is and which way it looks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MapPose {
    /// The map's centre point: the rider or the unicorn (x, z).
    pub at: [f64; 2],
    /// The map's up (compass bearing, rad) it turns to: the road's
    /// direction while riding, north (0) in flight.
    pub up: f64,
    /// The arrow's bearing (rad): the rider's or the unicorn's heading.
    pub arrow: f64,
    /// Where the arrow sits (share of the map's size).
    pub anchor: [f32; 2],
    pub flight: bool,
}

/// The map's pose: heading-up on the local rider (lower third), or in
/// Unicorn flight north-up, centred on the unicorn (spec 3.2 Q7: the
/// unicorn banks, circles and looks around freely, so a heading-up map
/// would spin with every turn; north-up reads like a map of the land
/// below, and the arrow shows where it flies).
pub fn map_pose(view: &RideView) -> Option<MapPose> {
    if let Some(f) = &view.flight {
        // The flight's yaw is counter-clockwise from north, a bearing
        // clockwise (`ocw_sim::god`: forward = (−sin yaw, −cos yaw)).
        return Some(MapPose {
            at: [f.pos[0], f.pos[2]],
            up: 0.0,
            arrow: -f.yaw,
            anchor: ocw_map::view::FLIGHT_ANCHOR,
            flight: true,
        });
    }
    let local = view.local()?;
    let track = view.track(local.id);
    let s = track.sample(local.state.distance);
    let p = s.offset_position(local.state.lateral_offset);
    let road = bearing(s.direction);
    Some(MapPose {
        at: [p[0], p[2]],
        up: road,
        arrow: road + local.state.heading,
        anchor: ocw_map::view::RIDER_ANCHOR,
        flight: false,
    })
}

/// The route layer's lines now and their key (rebuilt when it changes).
/// The route layer's key: it changes when the lines must be drawn again
/// (every 400 m, a new path or junction choice); cheap, every frame.
fn route_key(view: &RideView) -> Option<u64> {
    if view.wild {
        return None;
    }
    let local = view.local()?;
    let bucket = (local.state.distance / 400.0).floor() as i64;
    let mut key = bucket as u64;
    let mut mix = |v: u64| key = key.wrapping_mul(0x100_0000_01b3) ^ v;
    if let Some(path) = view.paths.get(&local.id) {
        mix(Arc::as_ptr(path) as usize as u64);
        mix(path.next_index());
        mix(path.end_m().to_bits());
        if let Some(j) = &view.junction {
            mix(j.selected as u64 + 1);
            mix(u64::from(j.locked));
            mix(j.exits.len() as u64);
        }
    } else {
        mix(view.route.length().to_bits());
    }
    Some(key)
}

fn route_lines(view: &RideView, ahead: &LookAhead) -> Option<(u64, RouteLines)> {
    // Part of the "map route" total. Distinguish the preview from
    // drawing the tiles when a junction offers several exits.
    let _work = crate::frame_load::Work::start("map route lines");
    let key = route_key(view)?;
    let local = view.local()?;
    let d = local.state.distance;
    let bucket = (d / 400.0).floor() as i64;
    let mut lines = RouteLines::default();
    if let Some(path) = view.paths.get(&local.id) {
        // Free ride: the path behind, the preview ahead (the selected
        // exit, the defaults after it), the next junction's other exits.
        let from = bucket as f64 * 400.0;
        lines.behind = track_line(path.as_ref(), from - 1600.0, d + 1.0, 8.0);
        if let Some(j) = &view.junction {
            let at = d + j.distance_m;
            for i in 0..j.exits.len() {
                if i == j.selected {
                    continue;
                }
                if let Some(p) = path.preview(d, j.distance_m.max(0.0) + 220.0, Some(i)) {
                    lines.exits.push(track_line(&p, at, at + 200.0, 6.0));
                }
            }
        }
        let track = ahead.track(view, local.id);
        lines.ahead = track_line(track, d - 1.0, from + 2400.0, 8.0);
        // A route's off-road parts in their own colour (spec 2.2.1).
        let mut at = from - 1600.0;
        while let Some((s, len)) = path.off_road_ahead(at) {
            if s > from + 2400.0 {
                break;
            }
            lines
                .off_road
                .push(track_line(path.as_ref(), s, s + len, 4.0));
            at = s + len + 0.1;
        }
    } else {
        // A route: the whole route around the rider.
        let from = bucket as f64 * 400.0;
        lines.behind = track_line(&view.route, from - 1600.0, d + 1.0, 8.0);
        lines.ahead = track_line(&view.route, d - 1.0, from + 4000.0, 8.0);
    }
    Some((key, lines))
}

/// The density (texels per map point × 4) for the window's pixels.
fn density4(window: Option<&Window>, ui_scale: f32) -> u32 {
    let k = window.map_or(1.0, |w| w.scale_factor()) * ui_scale;
    ((k * 4.0).round() as u32).clamp(4, 6)
}

#[allow(clippy::too_many_arguments)]
#[allow(clippy::type_complexity)] // a Bevy system: disjoint UI queries
fn update_map(
    (time, units, zoom_mode, mut labels, ui_scale): (
        Res<Time>,
        Option<Res<Units>>,
        Res<MapZoom>,
        ResMut<NaviMapLabels>,
        Option<Res<UiScale>>,
    ),
    view: Option<Res<RideView>>,
    world: Option<Res<crate::package::PackageWorld>>,
    ahead: Res<LookAhead>,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    mut info: ResMut<NaviMapInfo>,
    (mut images, mut patches): (ResMut<Assets<Image>>, ResMut<TexturePatches>),
    mut materials: ResMut<Assets<NaviMapMaterial>>,
    mut cache: Local<Cache>,
    screen: Query<&MaterialNode<NaviMapMaterial>, With<Screen>>,
    mut parts: ParamSet<(
        Query<(&mut Node, &mut UiTransform), With<RiderArrow>>,
        Query<(&Dot, &mut Node, &mut BackgroundColor)>,
        Query<(
            &Label,
            &mut Node,
            &mut Text,
            &mut TextFont,
            &mut TextColor,
            &mut BackgroundColor,
        )>,
        Query<&mut UiTransform, With<Compass>>,
        Query<&mut Node, With<ScaleBar>>,
        Query<(&crate::here::HereMapPart, &mut Node)>,
    )>,
    mut texts: ParamSet<(
        Query<&mut Text, (With<BannerDistance>, Without<Label>)>,
        Query<(&mut Text, &mut TextFont), (With<BannerStreet>, Without<Label>)>,
        Query<&mut Text, (With<ScaleText>, Without<Label>)>,
        Query<&mut Text, (With<ZoomText>, Without<Label>)>,
    )>,
    (viewer, mut frame, navi): (
        Res<MapViewer>,
        ResMut<NaviMapFrame>,
        Res<crate::navi_screens::NaviShown>,
    ),
    (mut banner_bg, mut banner_icon, arrow_image, mut scale_ink): (
        Query<&mut BackgroundColor, (With<BannerBox>, Without<Dot>, Without<Label>)>,
        Query<(&ImageNode, &ChildOf, &mut Visibility), With<BannerIcon>>,
        Query<&ImageNode, With<RiderArrow>>,
        Query<&mut TextColor, (With<ScaleText>, Without<Label>)>,
    ),
) {
    let Some(view) = view else { return };
    let on_navi = info.rect.is_some();
    if !on_navi && viewer.size.is_none() {
        return;
    }
    let Ok(mat_node) = screen.single() else {
        return;
    };
    let cache = &mut *cache;
    let Some(pose) = map_pose(&view) else {
        return;
    };
    let (rider, rider_bearing) = (pose.at, pose.arrow);
    let Some(local) = view.local() else { return };
    let dt = time.delta_secs_f64();
    // The navi's map, or the other screen's while the navi is hidden; the
    // textures reach as far as the larger one needs.
    let own = Vec2::from(info.map).max(Vec2::ONE);
    let size = match viewer.size {
        Some(v) if !on_navi => Vec2::from(v).max(Vec2::ONE),
        _ => own,
    };
    let units = units.map_or(Units::Metric, |u| *u);
    let imperial = units == Units::Imperial;
    // The source (the world set's loaded packages).
    let key = cache.source.as_ref().and_then(|s| s.0);
    let now_key = world.as_ref().map(|w| {
        let s = &w.set;
        (Arc::as_ptr(s) as usize, s.generation(), s.tiles_version())
    });
    if cache.source.is_none() || key != now_key {
        let _work = crate::frame_load::Work::start("map source");
        let before = cache.source.take().map(|s| s.1);
        cache.source = Some(source_of(world.as_deref(), before.as_deref()));
        cache.generation += 1;
        // The place names of the loaded packages.
        let names = cache
            .source
            .as_ref()
            .map(|s| labels_of(&s.1))
            .unwrap_or_default();
        if labels.0 != names {
            labels.0 = names;
        }
        cache.labels_shown.clear();
        cache.route_passes =
            route_crosses(&labels.0, &[&cache.route_path[0], &cache.route_path[1]]);
    }
    let src = cache
        .source
        .as_ref()
        .map(|s| s.1.clone())
        .expect("set above");
    // Heading, zoom, look.
    let heading = match cache.heading {
        Some(h) => smooth_heading(h, pose.up, dt, 0.45),
        None => pose.up,
    };
    cache.heading = Some(heading);
    let anchor_v = match cache.anchor_v {
        Some(a) => {
            let k = 1.0 - (-(dt as f32) / 0.35).exp();
            let v = a + (pose.anchor[1] - a) * k;
            if (v - pose.anchor[1]).abs() < 1e-3 {
                pose.anchor[1]
            } else {
                v
            }
        }
        None => pose.anchor[1],
    };
    cache.anchor_v = Some(anchor_v);
    let anchor_uv = [pose.anchor[0], anchor_v];
    let ahead_px = f64::from(size.y) * f64::from(anchor_v);
    let junction_m = view.junction.as_ref().map(|j| j.distance_m);
    let auto_level = match &view.flight {
        Some(f) => cache
            .zoom
            .update_flight(f.speed_mps, f.height_m, ahead_px, dt),
        None => cache
            .zoom
            .update(local.state.speed, junction_m, ahead_px, dt),
    };
    let level = match zoom_mode.0 {
        ZoomMode::Auto => auto_level,
        ZoomMode::Fixed(i) => i.min(ZOOM_LEVELS.len() - 1),
    };
    let target_mpp = ZOOM_LEVELS[level];
    cache.mpp = if cache.mpp > 0.0 {
        ease_zoom(cache.mpp, target_mpp, dt, 0.35)
    } else {
        target_mpp
    };
    let shade = cache
        .daylight
        .update(view.sky.as_ref().map(|s| s.sky.sun.elevation_deg));
    let pal = Palette::of(shade);
    let nview = NaviView {
        rider,
        heading,
        m_per_px: cache.mpp,
        size: [size.x, size.y],
        anchor_uv,
    };
    let mut d4 = density4(
        windows.single().ok(),
        ui_scale.as_ref().map_or(1.0, |s| s.0),
    );
    let mut reach_pts = f64::from(nview.reach_px());
    if let Some(v) = viewer.size {
        d4 = d4.max(viewer.density4.clamp(4, 6));
        let other = NaviView { size: v, ..nview };
        reach_pts = reach_pts.max(f64::from(other.reach_px()));
    }
    let n = slots_for(reach_pts * f64::from(d4) / 4.0 * 1.25);
    let want = Look {
        level,
        shade,
        density4: d4,
        n,
        generation: cache.generation,
    };
    // A new look: build it in the back buffer (or at once, the first time).
    let new_buffer = |images: &mut Assets<Image>, look: Look| Buffer {
        look,
        ring: Ring::new(look.n, look.m_per_texel()),
        image: images.add(ring_image(look.n as u32 * TILE_PX)),
    };
    if cache.front.is_none() {
        cache.front = Some(new_buffer(&mut images, want));
        cache.route_dirty = true;
    } else if cache.front.as_ref().is_some_and(|f| f.look != want)
        && cache.back.as_ref().is_none_or(|b| b.look != want)
    {
        cache.back = Some(new_buffer(&mut images, want));
    }
    // Draw the missing tiles: the back buffer's first (it replaces the
    // front), within the budget; the visible ones of the front always.
    let start = Instant::now();
    let mut drawn = 0u64;
    let reach_for = |b: &Buffer, mpp: f64| reach_pts * mpp / b.look.m_per_texel();
    let mpp = cache.mpp;
    for which in [1usize, 0] {
        let buf = if which == 1 {
            cache.back.as_mut()
        } else {
            cache.front.as_mut()
        };
        let Some(buf) = buf else { continue };
        let stale = buf.ring.follow(rider);
        let missing = buf.ring.missing(rider);
        if stale.is_empty() && missing.is_empty() {
            continue;
        }
        let image = buf.image.id();
        for s in stale {
            patches.push(slot_patch(image, &buf.ring, s, None));
        }
        let visible = reach_for(buf, mpp) / f64::from(TILE_PX) + 1.0;
        let rt = buf.ring.tile_at(rider);
        for k in missing {
            let near = f64::from((k.0 - rt.0).abs().max((k.1 - rt.1).abs())) <= visible;
            let over = start.elapsed().as_secs_f64() > BUDGET_S;
            if over && !(which == 0 && near) {
                break;
            }
            let spec = TileSpec {
                ix: k.0,
                iz: k.1,
                m_per_texel: buf.look.m_per_texel(),
                density: buf.look.density(),
            };
            let tile = render_base_tile(&src, &Palette::of(buf.look.shade), &spec);
            let slot = buf.ring.slot(k);
            patches.push(slot_patch(image, &buf.ring, slot, Some(tile)));
            buf.ring.mark(k);
            drawn += 1;
        }
    }
    info.tiles_drawn += drawn;
    if drawn > 0 {
        crate::frame_load::note_work("map tiles", start.elapsed());
    }
    let mut rev = frame.rev + drawn;
    // Swap when the back buffer has what the map shows.
    if let Some(b) = &cache.back
        && b.ring.complete_within(rider, reach_for(b, mpp) + 2.0)
    {
        cache.front = cache.back.take();
        cache.route_dirty = true;
    }
    let Some(front) = cache.front.as_ref() else {
        return;
    };
    let flook = front.look;
    let fring = front.ring.clone();
    let fimage = front.image.clone();
    // The route layer: same ring as the front.
    let route_work = crate::frame_load::Work::start("map route");
    let rkey = route_key(&view).map(|k| (k, flook.level as i64, flook.shade));
    if cache.route_key != rkey {
        // Some -> None must invalidate the previous route, including the
        // filled texture slots, pass labels and distance counter. Empty
        // lines make the regular tile pass clear just the occupied slots.
        let lines = route_lines(&view, &ahead)
            .map(|(_, l)| l)
            .unwrap_or_default();
        cache.route_key = rkey;
        cache.route_lines = lines.lines(&Palette::of(flook.shade));
        cache.route_dirty = true;
        cache.route_passes = route_crosses(&labels.0, &[&lines.ahead, &lines.behind]);
        info.route_ahead_m = lines
            .ahead
            .windows(2)
            .map(|p| (p[1][0] - p[0][0]).hypot(p[1][1] - p[0][1]))
            .sum();
        cache.route_path = [lines.ahead, lines.behind];
    }
    let route_side = fring.size_texels();
    let route_ok = cache
        .route_image
        .as_ref()
        .and_then(|h| images.get(h))
        .is_some_and(|i| i.width() == route_side);
    if !route_ok {
        cache.route_image = Some(images.add(ring_image(route_side)));
        cache.route_filled = vec![false; (fring.n * fring.n) as usize];
        cache.route_dirty = true;
    }
    if cache.route_dirty || cache.route_ring.as_ref().is_none_or(|r| r.n != fring.n) {
        cache.route_ring = Some(Ring::new(fring.n, fring.m_per_texel));
        // A full redraw: a new ring misses every slot, and each is written
        // below (an empty one cleared).
        cache.route_dirty = false;
        rev += 1;
    }
    let Cache {
        route_ring,
        route_image,
        route_lines: lines,
        route_filled: filled,
        ..
    } = &mut *cache;
    if let (Some(rring), Some(h)) = (route_ring.as_mut(), route_image.as_ref()) {
        rring.m_per_texel = fring.m_per_texel;
        let stale = rring.follow(rider);
        let missing = rring.missing(rider);
        if !stale.is_empty() || !missing.is_empty() {
            rev += 1;
        }
        for s in stale {
            if std::mem::take(&mut filled[s]) {
                patches.push(slot_patch(h.id(), rring, s, None));
            }
        }
        let tiles = route_tiles(lines, flook, &missing);
        for (k, tile) in missing.into_iter().zip(tiles) {
            let slot = rring.slot(k);
            let had = std::mem::replace(&mut filled[slot], tile.is_some());
            if had || tile.is_some() {
                patches.push(slot_patch(h.id(), rring, slot, tile));
            }
            rring.mark(k);
        }
    }
    drop(route_work);
    // The material: the front texture turned heading-up.
    *frame = NaviMapFrame {
        base: fimage.clone(),
        route: cache.route_image.clone().unwrap_or_default(),
        rev,
        at: rider,
        heading,
        arrow: rider_bearing,
        anchor_uv,
        m_per_px: cache.mpp,
        shade,
        m_per_texel: flook.m_per_texel(),
        ring_texels: f64::from(fring.size_texels()),
        window: fring.window_texels(),
        crossed: cache.route_passes.clone(),
    };
    let params = frame.params(&nview);
    if let Some(mut m) = materials.get_mut(&mat_node.0) {
        m.params = params;
        if m.base != fimage {
            m.base = fimage;
        }
        if let Some(r) = &cache.route_image
            && m.route != *r
        {
            m.route = r.clone();
        }
    }
    // The rider's arrow at the anchor, turned by the rider's own heading
    // against the map's.
    let a = nview.anchor();
    if let Ok((mut node, mut tf)) = parts.p0().single_mut() {
        let (l, t) = (px(a[0] - ARROW_PX / 2.0), px(a[1] - ARROW_PX / 2.0));
        if node.left != l || node.top != t {
            node.left = l;
            node.top = t;
        }
        let rot = Rot2::radians((rider_bearing - heading) as f32);
        if tf.rotation != rot {
            tf.rotation = rot;
        }
    }
    if cache.arrow_shade != Some(shade)
        && let Ok(img) = arrow_image.single()
        && let Some(mut i) = images.get_mut(&img.image)
    {
        cache.arrow_shade = Some(shade);
        i.data = Some(rider_arrow(ICON_PX, [255, 120, 30, 255]));
    }
    // Other riders as dots; the own Echo rider's in its cyan (spec 7
    // *Echo bot*).
    let others: Vec<([f32; 2], bool)> = view
        .riders
        .iter()
        .filter(|r| !r.is_local)
        .filter_map(|r| {
            let s = view.track(r.id).sample(r.state.distance);
            let p = s.offset_position(r.state.lateral_offset);
            let sp = nview.to_screen([p[0], p[2]]);
            nview
                .inside(sp, 5.0, 9.0)
                .then_some((sp, Some(r.id) == view.echo))
        })
        .take(DOTS)
        .collect();
    let dot = pal.rider_dot;
    let dot_colour = Color::srgb_u8(dot[0], dot[1], dot[2]);
    let echo_colour = Color::srgb_u8(
        (ocw_core::ECHO_CYAN.0 >> 16) as u8,
        (ocw_core::ECHO_CYAN.0 >> 8) as u8,
        ocw_core::ECHO_CYAN.0 as u8,
    );
    for (Dot(i), mut node, mut bg) in &mut parts.p1() {
        match others.get(*i) {
            Some((s, echo)) => {
                node.display = Display::Flex;
                node.left = px(s[0] - 5.0);
                node.top = px(s[1] - 5.0);
                let c = if *echo { echo_colour } else { dot_colour };
                if bg.0 != c {
                    bg.0 = c;
                }
            }
            None => {
                if node.display != Display::None {
                    node.display = Display::None;
                }
            }
        }
    }
    // The rider's real place.
    let here = view.here.map_or([None, None], |h| {
        let r = (h.accuracy_m / nview.m_per_px) as f32;
        crate::here::map_boxes(nview.to_screen(h.at), r, nview.size)
    });
    for (part, mut node) in &mut parts.p5() {
        match here[usize::from(!part.0)] {
            Some([left, top, side]) => {
                node.display = Display::Flex;
                (node.left, node.top) = (px(left), px(top));
                (node.width, node.height) = (px(side), px(side));
            }
            None => {
                if node.display != Display::None {
                    node.display = Display::None;
                }
            }
        }
    }
    // Place names: by zoom, decluttered, clear of the map's marks.
    let marks = navi_marks(nview.size, nview.anchor());
    let shown = navi_labels_with(
        &labels.0,
        &nview,
        &marks,
        6.0,
        &cache.labels_shown,
        &cache.route_passes,
        LABELS,
    );
    cache.labels_shown = shown.iter().map(|l| l.index as u32).collect();
    let ink = if shade == Shade::Night {
        Color::srgb(0.93, 0.94, 0.97)
    } else {
        Color::srgb(0.12, 0.12, 0.15)
    };
    // The pill behind a name: the map's ground colour, translucent.
    let g = pal.ground;
    let pill = Color::srgba_u8(g[0], g[1], g[2], 205);
    for (Label(i), mut node, mut text, mut font, mut colour, mut bg) in &mut parts.p2() {
        match shown.get(*i) {
            Some(l) => {
                let name = labels.0[l.index].text();
                let (size, _) = navi_label_font(labels.0[l.index].rank);
                // The box the layout placed (moved into the map when the
                // name is near its edge), not one centred on the place.
                node.display = Display::Flex;
                node.left = px(l.min[0]);
                node.width = px(l.max[0] - l.min[0]);
                node.top = px(l.min[1]);
                // The size follows the name's rank: set with the name.
                if text.0 != name {
                    text.0 = name;
                    font.font_size = size.into();
                }
                if colour.0 != ink {
                    colour.0 = ink;
                }
                if bg.0 != pill {
                    bg.0 = pill;
                }
            }
            None => {
                if node.display != Display::None {
                    node.display = Display::None;
                }
            }
        }
    }
    // The compass needle points north.
    let nv = nview.north();
    if let Ok(mut tf) = parts.p3().single_mut() {
        let rot = Rot2::radians(nv[0].atan2(-nv[1]));
        if tf.rotation != rot {
            tf.rotation = rot;
        }
    }
    // The scale bar.
    let (bar_px, bar_label) = scale_bar(cache.mpp, SCALE_MAX_PX, imperial);
    if let Ok(mut node) = parts.p4().single_mut() {
        let w = px(bar_px.round() as f32);
        if node.width != w {
            node.width = w;
        }
    }
    let set = |t: &mut Text, s: &str| {
        if t.0 != s {
            t.0 = s.to_string();
        }
    };
    if let Ok(mut t) = texts.p2().single_mut() {
        set(&mut t, &bar_label);
    }
    // The scale's colour follows the map (light at night).
    let ink = if shade == Shade::Night {
        Color::srgb(0.9, 0.92, 0.95)
    } else {
        Color::srgb(0.1, 0.1, 0.12)
    };
    for mut c in &mut scale_ink {
        if c.0 != ink {
            c.0 = ink;
        }
    }
    let zoom_label = match zoom_mode.0 {
        ZoomMode::Auto => format!("AUTO {}", level + 1),
        ZoomMode::Fixed(i) => format!("ZOOM {}", i + 1),
    };
    if let Ok(mut t) = texts.p3().single_mut() {
        set(&mut t, &zoom_label);
    }
    // The banner: the next turn; in flight the height and the speed.
    let b = navi_unit::turn(&view, units);
    if let Ok(mut t) = texts.p0().single_mut() {
        set(&mut t, b.distance.as_deref().unwrap_or(""));
    }
    if let Ok((mut t, mut f)) = texts.p1().single_mut() {
        let (street, size) = street_line(
            &b.street,
            view.flight.is_some(),
            crate::navi_screens::screen_width(navi.screen, &info),
        );
        set(&mut t, &street);
        if f.font_size != FontSize::Px(size) {
            f.font_size = size.into();
        }
    }
    let turn_key = navi_unit::turn_deg(&b);
    let show_arrow = !view.wild || view.flight.is_some();
    if let Ok((icon, parent, mut visible)) = banner_icon.single_mut() {
        let arrow = if show_arrow {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
        if *visible != arrow {
            *visible = arrow;
        }
        if cache.turn_key != Some(turn_key)
            && let Some(mut i) = images.get_mut(&icon.image)
        {
            cache.turn_key = Some(turn_key);
            i.data = turn_icon(turn_key).data;
        }
        if let Ok(mut bg) = banner_bg.get_mut(parent.parent()) {
            let c = navi_unit::turn_ground(shade == Shade::Night);
            if bg.0 != c {
                bg.0 = c;
            }
        }
    }
    // The text exposed by the browser must match the visible banner.
    let text = if show_arrow { b.text() } else { b.street };
    let auto = zoom_mode.0 == ZoomMode::Auto;
    let flight = pose.flight;
    if info.banner != text
        || info.level != level + 1
        || info.auto != auto
        || info.shade != shade
        || info.flight != flight
        || info.centre != rider
    {
        info.banner = text;
        info.level = level + 1;
        info.auto = auto;
        info.shade = shade;
        info.flight = flight;
        info.centre = rider;
    }
}

/// The street on the banner of a screen `width` UI px wide, on one line
/// beside the arrow: smaller where it is long, cut with "…" where even that
/// is too wide (as on the unit in VR). In flight ("54 km/h, 080° E") the
/// speed alone rather than half a heading. The text and its font.
pub fn street_line(street: &str, flight: bool, width: f32) -> (String, f32) {
    let room = width - 3.0 * TURN_GAP - TURN_PX;
    let chars = street.chars().count().max(1) as f32;
    let font = (room / (chars * navi_unit::EM)).clamp(STREET_FONT_MIN, STREET_FONT);
    let font = (font * 2.0).floor() / 2.0;
    let text = navi_unit::fit(street, navi_unit::chars_in(room, font));
    match street.split_once(',') {
        Some((speed, _)) if flight && text != street => street_line(speed, false, width),
        _ => (text, font),
    }
}

/// The banner in Unicorn flight: the height above the ground and the
/// speed with the compass heading ("120 m up", "54 km/h, 080° E").
pub fn flight_banner(f: &crate::FlightView, imperial: bool) -> Banner {
    let units = if imperial {
        Units::Imperial
    } else {
        Units::Metric
    };
    let h = f.height_m.max(0.0);
    let height = if imperial {
        format!("{:.0} ft up", h / ocw_map::style::METRES_PER_FOOT)
    } else {
        format!("{h:.0} m up")
    };
    let (speed, unit) = units.speed(f.speed_mps * 3.6);
    let deg = ocw_sim::god::heading_deg(f.yaw);
    Banner {
        angle_deg: None,
        distance: Some(height),
        street: format!(
            "{speed:.0} {unit}, {deg:03.0}° {}",
            crate::hud::compass(deg)
        ),
    }
}

/// The banner of the ride now: the junction ahead (the exit that will be
/// taken), else the street ridden.
pub fn make_banner(view: &RideView, imperial: bool) -> Banner {
    if view.wild {
        return Banner {
            angle_deg: None,
            distance: None,
            street: "Wild mode".into(),
        };
    }
    let street_now = view
        .local()
        .map(|l| view.track(l.id).name_at(l.state.distance))
        .unwrap_or_default();
    let next = view
        .junction
        .as_ref()
        .filter(|j| j.distance_m > -5.0)
        .and_then(|j| {
            let e = j.exits.get(j.selected)?;
            Some((j.distance_m, e.angle_deg, e.name.as_str()))
        });
    if let Some(b) = off_road_banner(view, next.map(|n| n.0), imperial) {
        return b;
    }
    banner(next, &street_now, imperial)
}

/// The banner for a route's off-road part (spec 2.2.1 *Off-road parts of
/// a route*) under the rider ("off-road 120 m": what is left of it) or
/// ahead of them within 1 km and before the next junction ("↑ 250 m
/// off-road 340 m"); `None` otherwise.
pub fn off_road_banner(view: &RideView, junction_m: Option<f64>, imperial: bool) -> Option<Banner> {
    let local = view.local()?;
    let path = view.paths.get(&local.id)?;
    let d = local.state.distance;
    let (start, len) = path.off_road_ahead(d)?;
    let label = |m: f64| {
        format!(
            "{} {}",
            ocw_world::path::OFF_ROAD_NAME,
            ocw_map::navi::banner_distance(m.max(0.0), imperial)
        )
    };
    if start <= d {
        return Some(Banner {
            angle_deg: None,
            distance: None,
            street: label(start + len - d),
        });
    }
    let ahead = start - d;
    if ahead > 1000.0 || junction_m.is_some_and(|j| j < ahead) {
        return None;
    }
    Some(Banner {
        angle_deg: Some(0.0),
        distance: Some(ocw_map::navi::banner_distance(ahead, imperial)),
        street: label(len),
    })
}

#[cfg(test)]
#[path = "phone_hud_tests.rs"]
mod phone_hud_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ExitView, JunctionView};
    use ocw_world::Route;

    /// The supported windows: every 16:9 size from 1280 × 720 up and 4:3,
    /// with the HUD at 100 – 150 %.
    const SIZES: [(f32, f32); 9] = [
        (1280.0, 720.0),
        (1366.0, 768.0),
        (1600.0, 900.0),
        (1920.0, 1080.0),
        (2560.0, 1440.0),
        (3840.0, 2160.0),
        (1024.0, 768.0),
        (1280.0, 960.0),
        (1600.0, 1200.0),
    ];

    /// The other HUD elements in UI px for a window of `w` × `h` UI px:
    /// the elevation profile with the GPS line (bottom left), the voice
    /// panel (left, above it), the top panel (its height with the longest
    /// lines, as the top panel's fit test has them) and the top-right
    /// column (time stamp, REC, FPS).
    fn hud_boxes(w: f32, h: f32) -> (Rect, Rect, Vec<Rect>) {
        // Profile: 300 px chart + padding, at most 60 vw; GPS line under it.
        let pw = (300.0f32 + 16.0).min(0.6 * w);
        let profile = Rect::new(12.0, h - 12.0 - 56.0 - 30.0 - 24.0, 12.0 + pw, h - 12.0);
        // The voice HUD: bottom 120, left 12, at most 420 wide.
        let voice = Rect::new(
            12.0,
            h - 120.0 - 140.0,
            12.0 + 420.0f32.min(w - 24.0),
            h - 120.0,
        );
        // The top panel: the left part, its tall case (8 lines of text).
        let (top_w, top_h) = crate::hud::tests_support::tall_top_panel(w);
        let top = Rect::new(12.0, 12.0, 12.0 + top_w, top_h);
        // The top-right column: stamp, REC, FPS (about 110 px).
        let column = Rect::new(w - 12.0 - 230.0, 12.0, w - 12.0, 12.0 + 110.0);
        (profile, voice, vec![top, column])
    }

    /// Regression (2026-11-18): the place names were drawn under the other
    /// riders' dots ("Vadu" covered). The map screen's children stack
    /// dots < names < the rider's arrow and the marks, and every name has
    /// its backing pill.
    #[test]
    fn names_lie_over_the_dots_and_under_the_arrow() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::asset::AssetPlugin::default()))
            .init_asset::<Image>()
            .init_asset::<NaviMapMaterial>()
            .add_systems(Startup, spawn_device);
        app.update();
        let world = app.world_mut();
        let z = |world: &mut World, f: &dyn Fn(&EntityRef) -> bool| -> Vec<i32> {
            let mut q = world.query::<(EntityRef, &ZIndex)>();
            q.iter(world)
                .filter(|(e, _)| f(e))
                .map(|(_, z)| z.0)
                .collect()
        };
        let dots = z(world, &|e| e.contains::<Dot>());
        let names = z(world, &|e| e.contains::<Label>());
        let arrow = z(world, &|e| e.contains::<RiderArrow>());
        let compass = z(world, &|e| e.contains::<Compass>());
        assert_eq!((dots.len(), names.len(), arrow.len()), (DOTS, LABELS, 1));
        let top_dot = dots.iter().max().unwrap();
        assert!(names.iter().all(|n| n > top_dot && *n < arrow[0]));
        assert!(compass.iter().all(|c| *c > names[0]));
        // The names sit in the same parent as the dots (ZIndex compares
        // siblings) and have a backing.
        let mut q = world.query_filtered::<(&ChildOf, &BackgroundColor), With<Label>>();
        let parents: Vec<Entity> = q.iter(world).map(|(p, _)| p.parent()).collect();
        let mut d = world.query_filtered::<&ChildOf, With<Dot>>();
        let dot_parent = d.iter(world).next().unwrap().parent();
        assert!(parents.iter().all(|p| *p == dot_parent));
        let mut b = world.query_filtered::<&BackgroundColor, With<Label>>();
        assert!(b.iter(world).all(|c| c.0.alpha() > 0.5));
    }

    /// The map never overlaps the elevation profile, the junction fan, the
    /// voice panel, the top panel or the top-right column, stays in the
    /// lower right corner on screen, and has its preferred size on large
    /// windows – at every supported size and HUD scale.
    #[test]
    fn the_map_fits_every_window_beside_the_other_hud_elements() {
        for (pw, ph) in SIZES {
            for scale in [1.0f32, 1.25, 1.5] {
                let win = Vec2::new(pw, ph) / scale;
                let (profile, voice, above) = hud_boxes(win.x, win.y);
                let fan = fan_rect(win, Some(profile));
                let what = format!("{pw}×{ph} at {scale}");
                let fit = fit_map(win, fan, Some(profile), &above)
                    .unwrap_or_else(|| panic!("{what}: room for the map"));
                let r = fit.rect;
                for (name, o) in [("fan", fan), ("profile", profile), ("voice", voice)]
                    .into_iter()
                    .chain(above.iter().map(|a| ("top", *a)))
                {
                    assert!(
                        r.intersect(o).is_empty(),
                        "{what}: overlaps the {name}: {r:?} {o:?}"
                    );
                }
                assert!(r.min.x >= 0.0 && r.min.y >= 0.0, "{what}");
                assert!((r.max.x - (win.x - RIGHT_PX)).abs() < 0.5, "{what}: right");
                assert!(
                    (r.max.y - (win.y - BOTTOM_PX)).abs() < 0.5,
                    "{what}: bottom"
                );
                assert!(fit.map.x >= MAP_MIN_W, "{what}");
                let full = (fit.map.x * MAP_ASPECT).floor();
                assert!(fit.map.y <= full && fit.map.y >= full - TOP_ROW, "{what}");
                if pw >= 1920.0 && scale <= 1.25 {
                    assert_eq!(fit.map.x, MAP_W, "{what}: full size");
                    assert_eq!(fit.map.y, full, "{what}: full size");
                }
            }
        }
        // No room: hidden rather than overlapping.
        let win = Vec2::new(400.0, 300.0);
        assert!(fit_map(win, fan_rect(win, None), None, &[]).is_none());
    }

    /// The top row takes no navi away: where a column had just room for the
    /// device without it, the device is as wide and as high, its map lower.
    #[test]
    fn the_top_row_hides_no_navi() {
        for (win, phone) in [
            (Vec2::new(1280.0, 720.0), false),
            (Vec2::new(520.0, 1100.0), true),
        ] {
            let fan = fan_rect(win, None);
            let right = win.x - RIGHT_PX;
            let fit = |top: f32| {
                let above = [Rect::new(right - 400.0, 0.0, right, top)];
                if phone {
                    fit_map_compact(win, fan, None, &above)
                } else {
                    fit_map(win, fan, None, &above)
                }
            };
            let free = fit(0.0).unwrap();
            let bottom = free.rect.max.y;
            assert_eq!(free.map.y, (free.map.x * MAP_ASPECT).floor());
            // The box above ends where the device without the row began.
            let tight = fit(free.rect.min.y + TOP_ROW - GAP_PX).unwrap();
            assert_eq!(tight.map.x, free.map.x, "{win}: as wide");
            assert_eq!(tight.map.y, free.map.y - TOP_ROW, "{win}");
            assert_eq!(tight.rect.max.y, bottom);
            assert_eq!(tight.rect.min.y, free.rect.min.y + TOP_ROW, "{win}");
        }
    }

    /// The device as laid out by the UI, with the window's own fit, at its
    /// largest and on the smallest phone, by a street with a long name
    /// (2026-12-23, "Avenida del Mayorazgo de Franchy": the banner made the
    /// device wider than its map, a black strip stood beside it): on every
    /// screen it is as wide as the screen in it, and every text is inside.
    #[test]
    fn a_long_street_does_not_widen_the_device() {
        use crate::navi_screens::{
            FieldsPanel, NaviScreen, NaviScreens, draw_screens, draw_top, screen_width,
            update_screens,
        };
        let street = "Avenida del Mayorazgo de Franchy";
        for (w, h, map) in [(1920.0, 1080.0, 240.0), (320.0, 568.0, 121.0)] {
            let mut view = crate::status_line::tests::full_view();
            view.junction = Some(junction_view(120.0, 0));
            view.junction.as_mut().unwrap().exits[0].name = street.into();
            view.sky = Some(crate::sky::SkyView {
                sky: ocw_sky::Sky::at(1_782_907_200_000, &ocw_sky::Zone::utc(), (47.1, 9.5), 0.0),
                hud: String::new(),
            });
            if w < 500.0 {
                // The smallest phone has the full navi between junctions
                // only: the off-road part ahead is what its banner names.
                view.junction = None;
                view.route = Route::from_points(
                    "long",
                    street,
                    (0..400).map(|i| [f64::from(i) * 20.0, 0.0, 0.0]).collect(),
                    false,
                    6.0,
                )
                .unwrap();
            }
            let mut app = App::new();
            app.add_plugins((
                MinimalPlugins,
                bevy::asset::AssetPlugin::default(),
                bevy::window::WindowPlugin {
                    primary_window: Some(Window {
                        resolution: bevy::window::WindowResolution::new(w as u32, h as u32),
                        ..default()
                    }),
                    ..default()
                },
                bevy::input::InputPlugin,
                bevy::transform::TransformPlugin,
                bevy::image::ImagePlugin::default(),
                bevy::picking::DefaultPickingPlugins,
                bevy::text::TextPlugin,
                bevy::ui::UiPlugin,
                crate::font::UiFontPlugin,
                crate::hud_fit::HudFitPlugin,
            ))
            .init_asset::<NaviMapMaterial>()
            .init_asset::<TextureAtlasLayout>()
            .init_resource::<LookAhead>()
            .insert_resource(view)
            .add_systems(
                Startup,
                (spawn_device, move |mut c: Commands| {
                    // What the renderer would work out from the window.
                    let mut camera = Camera::default();
                    camera.computed.target_info = Some(bevy::camera::RenderTargetInfo {
                        physical_size: UVec2::new(w as u32, h as u32),
                        scale_factor: 1.0,
                    });
                    c.spawn((Camera2d, camera));
                }),
            )
            .add_systems(
                Update,
                (
                    fit_device,
                    update_screens,
                    draw_screens,
                    draw_top,
                    update_map,
                )
                    .chain(),
            );
            add_logic(&mut app);
            app.finish();
            for s in NaviScreen::DEFAULT {
                app.world_mut().resource_mut::<NaviScreens>().choose(s);
                for _ in 0..12 {
                    app.update();
                }
                let world = app.world_mut();
                let what = format!("{w}×{h} {s:?}");
                let info = world.resource::<NaviMapInfo>().clone();
                assert!((info.map[0] - map).abs() < 1.5, "{what}: {info:?}");
                let rect = |c: &ComputedNode, t: &UiGlobalTransform| {
                    let k = c.inverse_scale_factor();
                    Rect::from_center_size(t.translation * k, c.size() * k)
                };
                let mut q =
                    world.query_filtered::<(&ComputedNode, &UiGlobalTransform), With<Device>>();
                let device = q.single(world).map(|(c, t)| rect(c, t)).unwrap();
                let wide = screen_width(Some(s), &info) + bezel_extra().x;
                assert!((device.width() - wide).abs() < 2.7, "{what}: {device:?}");
                // The screen fills it: no strip beside it.
                let mut q = world.query::<(
                    &ComputedNode,
                    &UiGlobalTransform,
                    Has<Screen>,
                    Has<FieldsPanel>,
                )>();
                let inner = q
                    .iter(world)
                    .filter(|(c, _, map, fields)| (*map || *fields) && c.size().x > 0.0)
                    .map(|(c, t, ..)| rect(c, t))
                    .collect::<Vec<_>>();
                assert_eq!(inner.len(), 1, "{what}");
                assert!(
                    (device.width() - inner[0].width() - bezel_extra().x).abs() < 2.7,
                    "{what}: {device:?} {inner:?}"
                );
                // The rows over it, laid out: inside the device.
                let mut q = world.query::<(
                    &Text,
                    &ComputedNode,
                    &UiGlobalTransform,
                    Has<BannerStreet>,
                    Has<BannerDistance>,
                    Has<crate::navi_screens::ScreenTitle>,
                    Has<crate::navi_screens::ScreenClock>,
                )>();
                let mut texts = 0;
                for (t, c, tf, street_line, distance, title, clock) in q.iter(world) {
                    if !(street_line || distance || title || clock) || t.0.is_empty() {
                        continue;
                    }
                    texts += 1;
                    let r = rect(c, tf);
                    assert!(
                        r.min.x >= device.min.x && r.max.x <= device.max.x - BEZEL_PAD,
                        "{what}: {:?} {r:?} in {device:?}",
                        t.0
                    );
                    if street_line {
                        assert!(t.0.starts_with("Avenida"), "{what}: {:?}", t.0);
                    }
                }
                assert!(texts >= 3, "{what}: {texts} texts");
            }
        }
    }

    /// The clock's next minute changes one text: no tile and no route of the
    /// map is drawn again, the ring textures stay the same.
    #[test]
    fn a_minute_does_not_redraw_the_map() {
        use crate::navi_screens::{
            NaviScreens, ScreenClock, draw_screens, draw_top, update_screens,
        };
        let mut view = crate::status_line::tests::full_view();
        let sky = |minute: i64| crate::sky::SkyView {
            sky: ocw_sky::Sky::at(
                1_782_907_200_000 + minute * 60_000,
                &ocw_sky::Zone::utc(),
                (47.1, 9.5),
                0.0,
            ),
            hud: String::new(),
        };
        view.sky = Some(sky(0));
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::asset::AssetPlugin::default()))
            .init_asset::<Image>()
            .init_asset::<NaviMapMaterial>()
            .init_resource::<LookAhead>()
            .insert_resource(view)
            .add_systems(Startup, spawn_device)
            .add_systems(
                Update,
                (update_screens, draw_screens, draw_top, update_map).chain(),
            );
        add_logic(&mut app);
        app.insert_resource(NaviMapInfo {
            rect: Some([0.0, 0.0, 254.0, 350.0]),
            map: [240.0, 264.0],
            max_h: 500.0,
            max_w: 400.0,
            ..default()
        });
        let clock = |app: &mut App| {
            let w = app.world_mut();
            let mut q = w.query_filtered::<&Text, With<ScreenClock>>();
            q.single(w).unwrap().0.clone()
        };
        let drawn = |app: &App| {
            let w = app.world();
            let (i, f) = (w.resource::<NaviMapInfo>(), w.resource::<NaviMapFrame>());
            (i.tiles_drawn, f.rev, f.base.id(), f.route.id())
        };
        assert_eq!(
            app.world().resource::<NaviScreens>().shown(true),
            Some(crate::navi_screens::NaviScreen::Map)
        );
        for _ in 0..400 {
            app.update();
        }
        let before = drawn(&app);
        assert!(before.0 > 0, "the map is there");
        assert_eq!(clock(&mut app), "☼ 12:00");
        for minute in 1..=3 {
            app.world_mut().resource_mut::<RideView>().sky = Some(sky(minute));
            for _ in 0..20 {
                app.update();
            }
            assert_eq!(clock(&mut app), format!("☼ 12:0{minute}"));
            assert_eq!(drawn(&app), before, "minute {minute}");
        }
    }

    /// The street is on one line at every width of the navi.
    #[test]
    fn the_street_fits_the_banner() {
        for w in [120.0f32, 139.0, 156.0, 240.0, 340.0] {
            for street in [
                "",
                "Bergstrasse",
                "Carretera General de Puerto de la Cruz a Las Arenas",
                "54 km/h, 080° E",
            ] {
                let (text, font) = street_line(street, false, w);
                let wide = text.chars().count() as f32 * font * navi_unit::EM;
                assert!(wide <= w - 54.0 + 0.1, "{w}: {text:?} at {font}");
                assert!((STREET_FONT_MIN..=STREET_FONT).contains(&font));
                assert!(text == street || text.ends_with('…'));
            }
        }
        assert_eq!(
            street_line("Bergstrasse", false, 156.0),
            ("Bergstrasse".into(), 12.5)
        );
        // In flight: the heading goes as a whole.
        let flight = |w| street_line("54 km/h, 080° E", true, w).0;
        assert_eq!(flight(240.0), "54 km/h, 080° E");
        assert_eq!(flight(121.0), "54 km/h");
    }

    /// The Status screen (spec 3.2 H2: the damage details left the top
    /// for it) fits the navi's column at every window size at 100 %: the
    /// fresh widget at every size and HUD scale up to 125 %, after a bad
    /// crash (long words, four effects, the loss) from 1366 × 768 at
    /// 100 % – grown to the left, never over the junction picker, the
    /// elevation profile or the boxes above.
    #[test]
    fn the_status_screen_fits_the_navi() {
        use crate::damage_hud::tests::{fresh, hurt};
        use crate::navi_screens::{StatusParts, status_height, status_width};
        let device =
            "Virtual trainer 200 W | trainer SIM +1.9 % (difficulty 50 %) | lean steering | keys"
                .len();
        for (pw, ph) in SIZES {
            for scale in [1.0f32, 1.25] {
                let win = Vec2::new(pw, ph) / scale;
                let (profile, voice, above) = hud_boxes(win.x, win.y);
                let fan = fan_rect(win, Some(profile));
                let fit = fit_map(win, fan, Some(profile), &above).unwrap();
                let w = status_width(fit.map.x, fit.max_w);
                let mut cases = vec![("fresh", fresh())];
                if scale < 1.1 && pw >= 1366.0 {
                    cases.push(("hurt", hurt()));
                }
                for (name, v) in cases {
                    let what = format!("{pw}×{ph} at {scale}, {name}");
                    let parts = StatusParts::fitting(w, fit.max_h, Some(&v), device);
                    assert_eq!(parts, StatusParts::ALL, "{what}: everything shows");
                    let h = status_height(w, Some(&v), device, parts).max(fit.map.y);
                    assert!(h <= fit.max_h, "{what}: {h} of {}", fit.max_h);
                    let size = Vec2::new(w, h) + bezel_extra();
                    let r = Rect::from_corners(fit.rect.max - size, fit.rect.max);
                    for (n, o) in [("fan", fan), ("profile", profile), ("voice", voice)]
                        .into_iter()
                        .chain(above.iter().map(|a| ("top", *a)))
                    {
                        assert!(r.intersect(o).is_empty(), "{what}: the {n}: {r:?} {o:?}");
                    }
                }
            }
        }
    }

    /// On a phone held sideways the Status screen has no height for
    /// everything while damage is on: it leaves parts out, it cuts none off.
    #[test]
    fn a_short_status_screen_leaves_parts_out() {
        use crate::damage_hud::tests::{fresh, hurt};
        use crate::navi_screens::{StatusParts, status_height};
        // The room of 932 × 430 and of 844 × 390 (UI px).
        let mut one = fresh();
        one.rider.word = "hurt".into();
        one.rider_effect = Some("-6 % power".into());
        one.labels = vec!["rear wheel buckled: +23 % rolling resistance".into()];
        for room in [205.0, 225.0, 260.0, 300.0, 600.0] {
            for v in [fresh(), one.clone()] {
                let p = StatusParts::fitting(200.0, room, Some(&v), 80);
                let h = status_height(200.0, Some(&v), 80, p);
                assert!(h <= room, "{room}: {p:?} {h}");
            }
        }
        let p = |room| StatusParts::fitting(200.0, room, Some(&hurt()), 80);
        assert_eq!(p(1000.0), StatusParts::ALL);
        assert!(!p(100.0).device && !p(100.0).groups && !p(100.0).weather);
        assert_eq!(
            StatusParts::fitting(200.0, 100.0, None, 80),
            StatusParts::ALL
        );
    }

    /// Every layout of a field screen (spec 3.2 H3: 1, 2, 4, 6, 8 fields)
    /// fits the navi's column where the map does; the panel grows up where
    /// eight fields need more than the map's height.
    #[test]
    fn every_layout_fits_the_navi() {
        use crate::navi_config::LAYOUTS;
        use crate::navi_screens::fields_height;
        for (pw, ph) in SIZES {
            for scale in [1.0f32, 1.25] {
                let win = Vec2::new(pw, ph) / scale;
                let (profile, _, above) = hud_boxes(win.x, win.y);
                let fan = fan_rect(win, Some(profile));
                let fit = fit_map(win, fan, Some(profile), &above).unwrap();
                for n in LAYOUTS {
                    let h = fields_height(fit.map.x, n);
                    assert!(
                        h.max(fit.map.y) <= fit.max_h,
                        "{pw}×{ph} at {scale}, {n} fields: {h} of {}",
                        fit.max_h
                    );
                }
            }
        }
    }

    fn local_rider(distance: f64) -> crate::RiderView {
        crate::RiderView {
            id: ocw_core::RiderId(1),
            name: "Ada Rider".into(),
            state: ocw_sim::RiderState {
                distance,
                ..default()
            },
            power_w: 0.0,
            cadence_rpm: None,
            heart_rate_bpm: None,
            is_local: true,
            bike: Default::default(),
            look: None,
            parts: Vec::new(),
            crash: None,
            wobble: 0.0,
            damage: None,
            cue: Default::default(),
            signs: Default::default(),
        }
    }

    pub(super) fn junction_view(distance_m: f64, selected: usize) -> JunctionView {
        let exit = |angle_deg: f64, name: &str| ExitView {
            angle_deg,
            name: name.into(),
            dead_end: false,
            unpaved: false,
            steep: false,
            not_built: false,
        };
        JunctionView {
            distance_m,
            exits: vec![
                exit(-80.0, "Kirchweg"),
                exit(5.0, "Landstrasse"),
                exit(88.0, "Bahnhofstrasse"),
            ],
            selected,
            default: 1,
            locked: false,
            route: None,
        }
    }

    /// The banner shows the exit that will be taken with its distance and
    /// street; without a junction the street ridden now.
    #[test]
    fn the_banner_follows_the_junction_ahead() {
        let mut view = RideView::new(Route::test_loop());
        view.riders.push(local_rider(300.0));
        view.junction = Some(junction_view(247.0, 2));
        assert_eq!(make_banner(&view, false).text(), "↱ 250 m Bahnhofstrasse");
        view.junction = Some(junction_view(64.0, 0));
        assert_eq!(make_banner(&view, false).text(), "↰ 65 m Kirchweg");
        assert_eq!(make_banner(&view, true).distance.as_deref(), Some("200 ft"));
        // Passed: the street ridden.
        view.junction = Some(junction_view(-12.0, 0));
        assert_eq!(make_banner(&view, false).distance, None);
        view.junction = None;
        assert_eq!(make_banner(&view, false).angle_deg, None);
    }

    /// Spec 3.2 Q7 (2026-11-19: "show the map centred on the unicorn"):
    /// in Unicorn flight the map is shown, north-up, centred on the
    /// unicorn with its arrow turned to where it flies; riding, it is
    /// heading-up on the rider in the lower third. Without a local rider
    /// (the studio) it stays hidden.
    #[test]
    fn the_map_shows_in_flight_centred_on_the_unicorn() {
        let mut view = RideView::new(Route::test_loop());
        assert!(!map_wanted(&view), "no rider");
        view.riders.push(local_rider(300.0));
        assert!(map_wanted(&view));
        let ride = map_pose(&view).unwrap();
        assert!(!ride.flight);
        assert_eq!(ride.anchor, ocw_map::view::RIDER_ANCHOR);
        let road = bearing(view.route.sample(300.0).direction);
        assert!((ride.up - road).abs() < 1e-9);
        view.flight = Some(crate::FlightView {
            pos: [120.0, 640.0, -45.0],
            yaw: std::f64::consts::FRAC_PI_2, // facing west
            speed_mps: 15.0,
            height_m: 90.0,
            ..default()
        });
        assert!(map_wanted(&view), "shown in flight");
        let fly = map_pose(&view).unwrap();
        assert!(fly.flight);
        assert_eq!(fly.at, [120.0, -45.0], "centred on the unicorn");
        assert_eq!(fly.anchor, ocw_map::view::FLIGHT_ANCHOR);
        assert_eq!(fly.up, 0.0, "north-up");
        // West is a bearing of 270°: the arrow points left on the map.
        let west = ocw_map::view::direction(fly.arrow);
        assert!(
            (west[0] + 1.0).abs() < 1e-9 && west[1].abs() < 1e-9,
            "{west:?}"
        );
        // The projection: the unicorn in the middle of a 240 × 264 map.
        let v = NaviView {
            rider: fly.at,
            heading: fly.up,
            m_per_px: 2.0,
            size: [240.0, 264.0],
            anchor_uv: fly.anchor,
        };
        assert_eq!(v.to_screen(fly.at), [120.0, 132.0]);
        let b = flight_banner(view.flight.as_ref().unwrap(), false);
        assert_eq!(b.distance.as_deref(), Some("90 m up"));
        assert_eq!(b.street, "54 km/h, 270° W");
        assert_eq!(
            flight_banner(view.flight.as_ref().unwrap(), true)
                .distance
                .as_deref(),
            Some("295 ft up")
        );
    }

    #[test]
    fn a_full_route_redraw_matches_individual_tiles_in_ring_order() {
        #[cfg(not(target_arch = "wasm32"))]
        bevy::tasks::ComputeTaskPool::get_or_init(bevy::tasks::TaskPool::new);
        let look = Look {
            level: 1,
            shade: Shade::Day,
            density4: 5,
            n: 6,
            generation: 1,
        };
        let rider = [-12.0, 6.0];
        let mut ring = Ring::new(look.n, look.m_per_texel());
        ring.follow(rider);
        let keys = ring.missing(rider);
        let lines = RouteLines {
            ahead: vec![rider, [150.0, 80.0], [430.0, 100.0]],
            behind: vec![[-300.0, -240.0], rider],
            exits: vec![vec![[150.0, 80.0], [90.0, 250.0]]],
            ..default()
        }
        .lines(&Palette::of(look.shade));
        let tiles = route_tiles(&lines, look, &keys);
        assert_eq!(tiles.len(), keys.len());
        assert!(tiles.iter().any(Option::is_none));
        assert!(tiles.iter().any(Option::is_some));
        for (tile, key) in tiles.iter().zip(&keys) {
            let single = route_tiles(&lines, look, std::slice::from_ref(key));
            assert!(tile == &single[0], "tile {key:?}");
        }
    }

    /// The route layer: the route around the rider ahead and behind; free
    /// ride adds the other exits of the next junction.
    #[test]
    fn route_lines_follow_the_ride() {
        let mut view = RideView::new(Route::test_loop());
        view.riders.push(local_rider(300.0));
        let ahead = LookAhead::default();
        let (k1, lines) = route_lines(&view, &ahead).unwrap();
        assert!(lines.ahead.len() >= 2 && lines.behind.len() >= 2);
        let p = view.route.sample(300.0).position;
        let first = lines.ahead[0];
        let near =
            |a: [f64; 2], b: [f64; 3]| ((a[0] - b[0]).powi(2) + (a[1] - b[2]).powi(2)).sqrt() < 2.0;
        assert!(near(first, p));
        assert!(lines.exits.is_empty(), "a route has no exits drawn");
        // The same 400 m: the same key; farther: a new one.
        view.riders[0].state.distance = 350.0;
        assert_eq!(route_lines(&view, &ahead).unwrap().0, k1);
        view.riders[0].state.distance = 900.0;
        assert_ne!(route_lines(&view, &ahead).unwrap().0, k1);
    }

    /// Spec 2.2.1 *Off-road parts of a route*: the banner names the part
    /// ahead ("↑ 50 m off-road 130 m") and what is left of it while on it;
    /// the map draws it in its own colour.
    #[test]
    fn off_road_parts_show_in_the_banner_and_on_the_map() {
        use ocw_world::graph::EdgeId;
        use ocw_world::{GraphRoute, RidePath, RouteStep, TrackPoint, TrackStep};
        let net = Arc::new(ocw_world::plan::test_grid());
        let id = |a: u32, b: u32| {
            let e = (0..net.graph().edges.len())
                .find(|&e| net.edge(e).from.0 == a && net.edge(e).to.0 == b)
                .expect("a grid edge");
            net.edge(e).id
        };
        let (e01, e45): (EdgeId, EdgeId) = (id(0, 1), id(4, 5));
        let pt = |x, z| TrackPoint {
            x,
            z,
            y: None,
            surface: None,
        };
        // Along row 0 to 100 m, across the block to row 1, on along it.
        let route = GraphRoute {
            name: "Across".into(),
            steps: vec![
                RouteStep::Edge {
                    id: e01,
                    from_m: 0.0,
                    to_m: 100.0,
                },
                RouteStep::Track(TrackStep {
                    points: vec![pt(100.0, 60.0), pt(100.0, 140.0)],
                    from_edge: Some((e01, 100.0)),
                    to_edge: Some((e45, 100.0)),
                    trunks: Vec::new(),
                }),
                RouteStep::Edge {
                    id: e45,
                    from_m: 100.0,
                    to_m: 200.0,
                },
            ],
            is_loop: false,
            off_road: Default::default(),
        };
        let plan = Arc::new(route.resolve(&net).unwrap());
        let mut path = RidePath::on_route(net.clone(), plan, 0.0, 0);
        path.extend(0.0, &mut |j| j.default);
        let (start, len) = path.off_road_ahead(0.0).unwrap();
        let mut view = RideView::new(Route::test_loop());
        view.riders.push(local_rider(start - 50.0));
        view.paths.insert(ocw_core::RiderId(1), Arc::new(path));
        let b = make_banner(&view, false);
        assert_eq!(b.distance.as_deref(), Some("50 m"));
        assert!(b.street.starts_with("off-road "), "{b:?}");
        assert!(b.text().contains("off-road"));
        // On it: what is left.
        view.riders[0].state.distance = start + len - 40.0;
        let b = make_banner(&view, false);
        assert_eq!(b.distance, None);
        assert_eq!(b.street, "off-road 40 m");
        // Far before it: the street.
        view.riders[0].state.distance = 0.0;
        assert!(off_road_banner(&view, None, false).is_some(), "within 1 km");
        assert!(
            off_road_banner(&view, Some(10.0), false).is_none(),
            "a junction first"
        );
        // The map's route layer has it.
        let (_, lines) = route_lines(&view, &LookAhead::default()).unwrap();
        assert_eq!(lines.off_road.len(), 1);
        // Across the field (the straight line is thinned to its ends).
        let l = &lines.off_road[0];
        assert!(l.iter().all(|p| (p[0] - 100.0).abs() < 25.0), "{l:?}");
        assert!(
            l.iter().any(|p| p[1] < 60.0) && l.iter().any(|p| p[1] > 140.0),
            "{l:?}"
        );
    }

    /// A tile goes to the GPU as its slot alone, an empty one clears it.
    #[test]
    fn tiles_land_in_their_slots() {
        let ring = Ring::new(4, 1.0);
        let tile = vec![7u8; (TILE_PX * TILE_PX * 4) as usize];
        let slot = ring.slot((5, -2));
        let id = AssetId::<Image>::default();
        let p = slot_patch(id, &ring, slot, Some(tile.clone()));
        assert_eq!(p.at, UVec2::from(ring.slot_origin(slot)));
        assert_eq!((p.size, p.data), (UVec2::splat(TILE_PX), tile));
        let p = slot_patch(id, &ring, slot, None);
        assert_eq!(p.data.len(), (TILE_PX * TILE_PX * 4) as usize);
        assert!(p.data.iter().all(|b| *b == 0));
        // The ring has no copy in RAM: nothing uploads it whole.
        let img = ring_image(ring.size_texels());
        assert!(img.data.is_none());
        assert_eq!(density4(None, 1.0), 4);
        assert_eq!(density4(None, 3.0), 6, "capped at 1.5 texels per point");
    }

    fn ride_view(distance: f64) -> RideView {
        let mut view = RideView::new(Route::test_loop());
        view.riders.push(local_rider(distance));
        view
    }

    /// Test the texture patches themselves. Ignoring a missing route key
    /// leaves an old line on the GPS until the next zoom or tile change.
    #[test]
    fn wild_clears_and_restores_the_route_layer_without_moving() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::asset::AssetPlugin::default()))
            .init_asset::<Image>()
            .init_asset::<NaviMapMaterial>()
            .init_resource::<LookAhead>();
        add_logic(&mut app);
        app.add_systems(Startup, spawn_device)
            .add_systems(Update, map_after_look_ahead());
        let mut view = ride_view(100.0);
        view.junction = Some(junction_view(120.0, 0));
        app.insert_resource(view);
        app.world_mut().resource_mut::<NaviMapInfo>().rect = Some([0.0, 0.0, 300.0, 300.0]);
        app.world_mut().resource_mut::<NaviMapInfo>().map = [260.0, 260.0];
        for _ in 0..30 {
            app.update();
        }
        let route = app.world().resource::<NaviMapFrame>().route.id();
        let patches = |app: &mut App| {
            std::mem::take(&mut app.world_mut().resource_mut::<TexturePatches>().0)
                .into_iter()
                .filter(|p| p.image == route)
                .map(|p| p.data.iter().any(|b| *b != 0))
                .collect::<Vec<_>>()
        };
        assert!(patches(&mut app).contains(&true));
        assert!(app.world().resource::<NaviMapInfo>().route_ahead_m > 0.0);
        app.world_mut().resource_mut::<RideView>().wild = true;
        app.update();
        let cleared = patches(&mut app);
        assert!(!cleared.is_empty() && !cleared.contains(&true));
        let info = app.world().resource::<NaviMapInfo>();
        assert_eq!(info.route_ahead_m, 0.0);
        assert_eq!(info.banner, "Wild mode");
        assert!(app.world().resource::<NaviMapFrame>().crossed.is_empty());
        assert_eq!(
            crate::navi_bar::next_junction_m(app.world().resource::<RideView>()),
            None
        );
        app.update();
        assert!(patches(&mut app).is_empty(), "no per-frame repaint");
        app.world_mut().resource_mut::<RideView>().wild = false;
        app.update();
        assert!(patches(&mut app).contains(&true));
        assert!(app.world().resource::<NaviMapInfo>().route_ahead_m > 0.0);
    }

    /// The map as the app draws it while the rider rides on (spec 11.4.2
    /// *Upload pacing*): the ring textures are never changed as assets –
    /// each change sent the whole 4 MB – and once the map is drawn a frame
    /// sends only the few tiles the ride brings into it.
    #[test]
    fn riding_sends_the_maps_new_tiles_not_its_whole_texture() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::asset::AssetPlugin::default()))
            .init_asset::<Image>()
            .init_asset::<NaviMapMaterial>()
            .init_resource::<TexturePatches>()
            .init_resource::<LookAhead>();
        add_logic(&mut app);
        app.add_systems(Startup, spawn_device)
            .add_systems(Update, update_map);
        app.insert_resource(ride_view(100.0));
        app.world_mut().resource_mut::<NaviMapInfo>().rect = Some([0.0, 0.0, 300.0, 300.0]);
        app.world_mut().resource_mut::<NaviMapInfo>().map = [260.0, 260.0];
        let mut sent = Vec::new();
        let mut cursor = app
            .world()
            .resource::<Messages<AssetEvent<Image>>>()
            .get_cursor_current();
        for i in 0..240 {
            app.insert_resource(ride_view(100.0 + f64::from(i)));
            app.update();
            let p = std::mem::take(&mut app.world_mut().resource_mut::<TexturePatches>().0);
            sent.push(p.iter().map(|p| p.data.len()).sum::<usize>());
            let images = app.world().resource::<Assets<Image>>();
            for e in cursor.read(app.world().resource::<Messages<AssetEvent<Image>>>()) {
                if let AssetEvent::Modified { id } = e {
                    let side = images.get(*id).map_or(0, |i| i.width());
                    assert!(side <= ICON_PX, "a {side} px texture changed whole");
                }
            }
        }
        assert!(sent.iter().sum::<usize>() > 0, "the map was drawn");
        // The start fills the rings; then a column of tiles at most.
        let later = sent[120..].iter().max().unwrap();
        assert!(*later <= 1 << 20, "{later} bytes in a frame");
    }

    /// Regression (2026-12-28, seen on the phone): in a free ride the route
    /// line ended at the next junction, because the map could be drawn
    /// before the look-ahead of the same frame and then kept that line. It
    /// goes on past the junction in the first frame of a new path, in
    /// whichever order the two systems were added.
    #[test]
    fn the_route_line_goes_on_past_the_next_junction() {
        for map_first in [true, false] {
            let mut app = App::new();
            app.add_plugins((MinimalPlugins, bevy::asset::AssetPlugin::default()))
                .init_asset::<Image>()
                .init_asset::<NaviMapMaterial>()
                .init_resource::<LookAhead>();
            add_logic(&mut app);
            app.add_systems(Startup, spawn_device);
            if map_first {
                app.add_systems(Update, map_after_look_ahead());
            }
            app.add_systems(Update, crate::hud::update_look_ahead);
            if !map_first {
                app.add_systems(Update, map_after_look_ahead());
            }
            app.insert_resource(ride_view(10.0));
            app.world_mut().resource_mut::<NaviMapInfo>().rect = Some([0.0, 0.0, 300.0, 300.0]);
            app.world_mut().resource_mut::<NaviMapInfo>().map = [260.0, 260.0];
            for _ in 0..120 {
                app.update();
            }
            let drawn = |app: &App| app.world().resource::<NaviMapInfo>().route_ahead_m;
            assert!(drawn(&app) > 0.0, "the map is drawn");
            let net = Arc::new(ocw_world::plan::test_grid());
            let path = ocw_world::RidePath::start(net, 0, 10.0, true, 10.0, 0);
            let end = path.end_m();
            assert!(end < 300.0, "the path itself ends at the junction: {end}");
            app.world_mut()
                .resource_mut::<RideView>()
                .paths
                .insert(ocw_core::RiderId(1), Arc::new(path));
            for frame in 0..30 {
                app.update();
                let m = drawn(&app);
                assert!(m > 1000.0, "map first {map_first}, frame {frame}: {m} m");
            }
        }
    }
}
