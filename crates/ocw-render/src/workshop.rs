//! The workshop scene (spec §14 Phase 4, 4A–4B): a generated room on its
//! own render layer with its own camera, the rider's bikes on the repair
//! stand and the wall hooks, part hotspots, the part picker, the ride
//! window. It draws only what the app puts into [`WorkshopView`] (the
//! scene model is Bevy-free in the app) and reports pointer events on its
//! panels as [`WorkshopPointer`] events, as the menu does.
//!
//! While the workshop is open the world's camera renders the ride into a
//! small image at a quarter of the window's size and 10 fps (the ride
//! window, off with `workshop.ride_window off`: then not at all); the
//! ride's own overlays are hidden and the workshop camera is the default
//! UI camera. Everything is spawned on opening and despawned on leaving.
//!
//! The changing corner (W4, spec 4C): the rider stands in front of the
//! mirror ([`RiderShow`]: the look with the character and the worn kit,
//! the picker's preview applied), seen over the shoulder and in the
//! mirror – a planar reflection: a second camera at the reflection of the
//! workshop camera renders the room at half resolution into an image
//! shown on the glass ([`mirror_cam`], [`mirror_uv`]; off with
//! `workshop.mirror off`: a direct front view instead). *Try on the bike*
//! puts the rider on the stand bike, pedalling slowly.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use bevy::asset::RenderAssetUsages;
use bevy::camera::visibility::RenderLayers;
use bevy::camera::{ClearColorConfig, RenderTarget};
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::picking::events::{PointerClick, PointerOut, PointerOver};
use bevy::picking::pointer::PointerButton;
use bevy::prelude::*;
use bevy::text::FontSize;
use bevy::window::{PrimaryWindow, WindowRef};
use ocw_assets::model::{Model, Primitive};
use ocw_assets::pose::bike_nodes;
use ocw_assets::workshop::Layout;
use ocw_core::{ProfileId, Rgb};

use crate::camera::FollowCamera;
use crate::gear::{self, GearMaterial};

/// The workshop's render layer (the world is on layer 0).
pub const LAYER: usize = 7;
/// Ride window: this share of the window width, at this frame rate.
pub const RIDE_WINDOW_VW: f32 = 20.0;
pub const RIDE_WINDOW_FPS: f32 = 10.0;

/// One bike in the garage as shown.
#[derive(Debug, Clone, PartialEq)]
pub struct BikeView {
    pub profile: ProfileId,
    /// The part models on it (`ocw_assets::bikes` variant ids; "stock" =
    /// the frame's own part).
    pub variants: Vec<String>,
    /// Frame paint (`None`: the rider's look's frame colour).
    pub paint: Option<Rgb>,
    /// The name card's lines (name, type and profile, weight, value).
    pub card: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HotspotView {
    /// World position (metres, the workshop's coordinates).
    pub pos: Vec3,
    pub label: String,
    pub focused: bool,
    /// The part's damage (spec §14 Phase 4 W6, Phase 12 Q6): the marker
    /// takes the status colour (the label says the condition in words);
    /// `None`: as new.
    pub damage: Option<ocw_sim::damage::Status>,
    /// Where the scene's model puts it on the window (logical px; the
    /// browser tests tap there, `window.ocw.workshop()`).
    pub screen: Option<Vec2>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PickerRowView {
    /// A group header shown above this row ("Equipped", "Owned", "Shop").
    pub group: Option<String>,
    pub left: String,
    pub right: String,
    pub locked: bool,
    /// The tile (spec 4B *Tiles*, when the picker shows tiles): the
    /// part's thumbnail …
    pub thumb: Option<crate::thumbs::ThumbKey>,
    /// … or a colour swatch (the mirror's skin and hair colours, 4N).
    pub swatch: Option<Rgb>,
    /// … its gain ("+0.8 % flat · −0.2 % climb") and weight ("−240 g")
    /// against the slot's base part, and whether the caps cut it.
    pub gain: String,
    pub weight: String,
    pub capped: bool,
    /// The row is what the rider has now (spec 4R: a ✓ and a solid frame).
    pub chosen: bool,
    /// The row is only previewed (focus, hover, ← / →; spec 4R): a lighter
    /// outline and the word *preview*; a press chooses it.
    pub previewed: bool,
    /// A field of the jersey designer (4C *Race number*): ‹ › beside the
    /// value step it with the pointer, √ chooses a previewed one.
    pub stepped: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct DialogView {
    pub title: String,
    pub text: String,
    pub buttons: Vec<String>,
    pub focus: usize,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PickerView {
    pub title: String,
    pub rows: Vec<PickerRowView>,
    pub focus: usize,
    pub detail: Vec<String>,
    /// Both cards side by side when a part is pinned (A) for comparing.
    pub compare: Option<Vec<String>>,
    pub dialog: Option<DialogView>,
    /// The rows as a grid of tiles with thumbnails and gains (spec 4B
    /// *Tiles*; the grid's model is `ocw_client::part_tiles`); `None`: a
    /// list.
    pub tiles: Option<TilesView>,
    /// A line under the title (the whole bike against the stock bike).
    pub subtitle: Option<String>,
    /// A row of colour swatches above the tiles (spec §14 Phase 4, 4N
    /// Q30 (a): the kit's own colours of shorts, socks, shoes, gloves).
    pub swatches: Option<SwatchRowView>,
    /// ‹ › beside the title step to the previous / next item (the
    /// dressing room: the body's items, 4C *Dressing room*).
    pub steps: bool,
    /// The race number's on-screen keys in place of the other rows (4C
    /// *Race number*): a mouse or a finger types it.
    pub keypad: bool,
    /// A line that may come under the title (the hint of a preview): its
    /// place is kept, the scene's note shows there without it – so nothing
    /// below moves under the pointer between two presses (the jersey
    /// designer, 4C *Race number*).
    pub kept_line: Option<String>,
}

/// A key of the race number's on-screen keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NumberKey {
    Digit(u8),
    /// No number.
    None,
    /// The last digit away.
    Erase,
    /// Chooses the number.
    Ok,
}

impl NumberKey {
    /// The keys as they lie: rows of five.
    pub const ROWS: [&'static [NumberKey]; 3] = [
        &[
            Self::Digit(1),
            Self::Digit(2),
            Self::Digit(3),
            Self::Digit(4),
            Self::Digit(5),
        ],
        &[
            Self::Digit(6),
            Self::Digit(7),
            Self::Digit(8),
            Self::Digit(9),
            Self::Digit(0),
        ],
        &[Self::None, Self::Erase, Self::Ok],
    ];

    pub fn label(self) -> String {
        match self {
            Self::Digit(d) => d.to_string(),
            Self::None => "none".into(),
            Self::Erase => "Del".into(),
            Self::Ok => "OK".into(),
        }
    }

    /// Its [`TapTarget`]: "key:4", "key:none", "key:del", "key:ok".
    fn target(self) -> String {
        format!("key:{}", self.label().to_lowercase())
    }
}

/// A kit picker's swatch row as shown (4N Q30 (a)): each swatch the
/// colour itself, the selected one outlined.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SwatchRowView {
    /// "Colour of the gloves: standard (black)".
    pub label: String,
    pub colours: Vec<Rgb>,
    pub selected: usize,
    /// The focus is on the row (not on a tile).
    pub focused: bool,
    /// The swatch of the standard colour (the model's own), marked "std"
    /// – it may look like a palette colour.
    pub standard: Option<usize>,
    /// The swatch the rider has now (spec 4R: solid frame and ✓); the
    /// selected one is only a preview while it differs.
    pub chosen: usize,
}

/// The tile grid as shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TilesView {
    /// Tiles per row.
    pub cols: usize,
    /// The first tile shown and how many (the app shows them all: tiles
    /// that do not fit the grid's rows lie in one swiped row, 4G *A row
    /// that swipes*).
    pub first: usize,
    pub shown: usize,
    /// Rows of the grid on a wide window (an upright one has room for
    /// one); more tiles than fit: one row that swipes ([`tile_strip`]).
    pub rows: usize,
}

/// The tiles lie in one row that swipes (spec 14 Phase 4, 4G *A row that
/// swipes*; the user's iPhone, 2026-12-19: a fourth helmet spilled out
/// of the panel): more tiles than the grid's rows hold – one row on an
/// upright window (`aspect` < 1), [`TilesView::rows`] on a wide one. Tiles
/// that fit stay a grid.
pub fn tile_strip(t: &TilesView, tiles: usize, aspect: f32) -> bool {
    let rows = if aspect < 1.0 { 1 } else { t.rows.max(1) };
    tiles.min(t.shown) > t.cols.max(1) * rows
}

/// What the workshop shows; written by the app's scene model.
#[derive(Resource, Debug, Clone, PartialEq)]
pub struct WorkshopView {
    pub open: bool,
    pub eye: Vec3,
    pub target: Vec3,
    /// Vertical field of view (rad).
    pub fov_y: f32,
    /// Hook `i` holds bike `i`; the stand's bike is shown on the stand.
    pub bikes: Vec<BikeView>,
    pub stand: usize,
    /// A swap: (going back to its hook, coming to the stand, progress 0…1).
    pub swap: Option<(usize, usize, f32)>,
    pub focus: Option<usize>,
    pub plus_focused: bool,
    pub hotspots: Vec<HotspotView>,
    pub picker: Option<PickerView>,
    /// The status strip (power, speed, trainer) and the balance.
    pub status: String,
    pub hearts: String,
    pub hint: String,
    pub caption: Option<String>,
    pub ride_window: bool,
    /// Touch mode: the ‹ Back button (spec §3.2.2).
    pub touch: bool,
    /// The scene has its own ‹ Back button in touch mode; off when the
    /// page has the way back (the browser's `?open=` from the account
    /// page: its *Back to my account* is the only Back, the user,
    /// 2026-12-01).
    pub own_back: bool,
    /// The ‹ Back button shows for the mouse too (the start room, spec
    /// 3.2.8: nothing else there leads to its list).
    pub back_by_mouse: bool,
    /// The dressing room's "‹ Workshop" at the left edge (spec 4C *Back
    /// to the workshop*; the user's iPhone, 2026-12-02: "add a clickable
    /// arrow on the left side that says < workshop"): `Some(focused)`
    /// while shown.
    pub to_workshop: Option<bool>,
    /// "Dressing room ›" at the right edge of the stand and the room's
    /// views (spec 4C *To the dressing room*; the user's iPhone,
    /// 2026-12-02: "similar to the workshop switch arrow, make one for the
    /// dressing room to go there from the bike stand"): `Some(focused)`
    /// while shown.
    pub to_dressing: Option<bool>,
    /// The garage door's "Go Ride! 🚴🏻" at the top left (spec 4C *Go
    /// Ride*; the user, 2026-12-05: 'Add a new button on the garage door
    /// "Go Ride! 🚴🏻"'): leaves the workshop into the ride;
    /// `Some(focused)` while shown.
    pub go_ride: Option<bool>,
    /// Where the sign is on the window (logical px; the tests click it).
    pub go_ride_at: Option<Vec2>,
    /// The rider's look's frame colour (bikes without paint).
    pub frame: Rgb,
    /// The rider in the changing corner (W4).
    pub rider: Option<RiderShow>,
    /// The mirror's reflection (off: low graphics quality).
    pub mirror: bool,
    /// The condition card (spec §14 Phase 4 W6): the stand bike's damaged
    /// parts with their repair prices and *Repair all*, or at the mirror
    /// the rider's injury and the time to heal; the first line is the
    /// title. Empty: no card.
    pub condition: Vec<String>,
    /// The helmet off (spec §14 Phase 4, 4N Q28): the worn kit's variants
    /// while it hangs on the hook beside the mirror; `None`: worn.
    pub helmet_on_hook: Option<Vec<String>>,
    /// The room's item with the focus of the keys, the pad or the mouse
    /// (where it is, its name; none for touch): a gold ring and its name.
    pub station_focus: Option<(Vec3, String)>,
    /// A station's name as the camera arrives there (its opacity 0 … 1).
    pub arrival: Option<(String, f32)>,
    /// The camera is flying (between two views; for the tests).
    pub moving: bool,
    /// The dressing room's tab and item (4C *Dressing room*), while the
    /// rider stands at the mirror – not drawn (the user, 2026-12-01: no
    /// strip of tabs, the body's markers open the items; the keyboard and
    /// the pad step them), for the tests.
    pub tabs: Option<DressTabsView>,
    /// The room's decoration (spec 14 Phase 4, 4P): what it is made of;
    /// `None`: the bare room.
    pub decor: Option<crate::workshop_decor::DecorView>,
    /// The start room (spec 3.2.8): the wall opposite the bikes has its own
    /// lights, for the things the rider reads there.
    pub wall_lights: bool,
    /// Its board of open rooms (spec 3.2.8 stage 5).
    pub board: Option<crate::room_board::BoardView>,
    /// Its wall calendar (stage 7).
    pub calendar: Option<crate::wall_calendar::CalendarView>,
}

/// The dressing room's tabs (the character editor, the body's regions,
/// *Try on*) and the open tab's slots – the state, not drawn.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DressTabsView {
    pub sections: Vec<String>,
    pub section: usize,
    pub slots: Vec<String>,
    pub slot: usize,
    /// The slot's picker is open (the slot is marked as open).
    pub open: bool,
}

impl Default for WorkshopView {
    fn default() -> Self {
        Self {
            open: false,
            eye: Vec3::new(0.0, 1.7, 4.0),
            target: Vec3::new(0.0, 1.2, 0.0),
            fov_y: 0.75,
            bikes: Vec::new(),
            stand: 0,
            swap: None,
            focus: None,
            plus_focused: false,
            hotspots: Vec::new(),
            picker: None,
            status: String::new(),
            hearts: String::new(),
            hint: String::new(),
            caption: None,
            ride_window: true,
            touch: false,
            own_back: true,
            back_by_mouse: false,
            to_workshop: None,
            to_dressing: None,
            go_ride: None,
            go_ride_at: None,
            frame: ocw_core::RiderLook::default().frame,
            rider: None,
            mirror: true,
            condition: Vec::new(),
            helmet_on_hook: None,
            tabs: None,
            station_focus: None,
            arrival: None,
            moving: false,
            decor: None,
            wall_lights: false,
            board: None,
            calendar: None,
        }
    }
}

/// Pointer events on the workshop's panels since the app last read them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkshopPointerEvent {
    Row(usize),
    RowClick(usize),
    /// The pointer left a row (spec 4R: the saved choice comes back
    /// unless the pointer is over another row soon).
    RowLeave,
    /// ‹ (−1) or › (+1) of the designer's row clicked or tapped.
    RowStep(usize, i8),
    /// *Up* / *Down* of a list too long for the panel: this row next.
    RowShow(usize),
    /// A key of the race number's on-screen keys.
    Key(NumberKey),
    /// Over / clicked swatch `i` of the swatch row (4N Q30 (a)).
    Swatch(usize),
    SwatchClick(usize),
    Button(usize),
    Back,
    /// A dressing-room tab / a slot of the open tab clicked or tapped.
    Section(usize),
    Tab(usize),
    /// The picker's ‹ / › (the previous / next item).
    SlotPrev,
    SlotNext,
    /// The dressing room's "‹ Workshop" (the room's overview).
    ToWorkshop,
    /// The stand's and the room's "Dressing room ›" (the dressing room).
    ToDressing,
    /// The garage door's "Go Ride! 🚴🏻" (out of the workshop, riding).
    GoRide,
}

#[derive(Resource, Debug, Default)]
pub struct WorkshopPointer(pub Vec<WorkshopPointerEvent>);

/// A built bike: the model with the parts, its hotspot anchors (bike
/// coordinates) and its box (near model only).
#[derive(Debug)]
pub struct BuiltBike {
    pub model: Model,
    pub anchors: Vec<(String, Vec3)>,
    pub bounds: (Vec3, Vec3),
    pub wheel_radius: f32,
    pub wheelbase: f32,
}

/// The key of a built bike.
pub type BikeKey = (ProfileId, Vec<String>);

/// Built bikes, shared by the app (anchors, boxes) and the renderer
/// (meshes): each build once.
#[derive(Resource, Clone, Default)]
pub struct BikeModels(Arc<Mutex<HashMap<BikeKey, Arc<BuiltBike>>>>);

impl BikeModels {
    pub fn get(&self, profile: ProfileId, variants: &[String]) -> Arc<BuiltBike> {
        let mut v: Vec<String> = variants.to_vec();
        v.sort();
        v.dedup();
        let key = (profile, v);
        let mut map = self.0.lock().expect("not poisoned");
        map.entry(key.clone())
            .or_insert_with(|| Arc::new(build_bike(profile, &key.1)))
            .clone()
    }
}

fn build_bike(profile: ProfileId, variants: &[String]) -> BuiltBike {
    let rider = ocw_assets::shipped::rider_model();
    let low = ocw_assets::shipped::rider_low_model();
    let ids: Vec<&str> = variants.iter().map(String::as_str).collect();
    let model = ocw_assets::bikes::build_with(profile, rider, low, &ids);
    let anchors = ocw_assets::bikes::HOTSPOT_SLOTS
        .iter()
        .filter_map(|s| {
            let i = model.node(&ocw_assets::bikes::hotspot_node(s))?;
            Some((s.to_string(), model.world(i).transform_point3(Vec3::ZERO)))
        })
        .collect();
    let far = model.node(bike_nodes::LOD1);
    let mut lo = Vec3::splat(f32::MAX);
    let mut hi = Vec3::splat(f32::MIN);
    for (i, n) in model.nodes.iter().enumerate() {
        if far.is_some_and(|f| model.is_below(i, f)) {
            continue;
        }
        let w = model.world(i);
        for p in &n.primitives {
            for v in &p.positions {
                let v = w.transform_point3(Vec3::from(*v));
                lo = lo.min(v);
                hi = hi.max(v);
            }
        }
    }
    let rig = ocw_assets::pose::BikeRig::from_model(&model).ok();
    BuiltBike {
        anchors,
        bounds: (lo, hi),
        wheel_radius: rig.map_or(0.34, |r| r.wheel_radius),
        wheelbase: rig.map_or(1.0, |r| r.wheelbase),
        model,
    }
}

/// Where bike `i` is: on the stand, on its hook, or on its way during a
/// swap (an arc up and over, 1.2 s).
pub fn bike_pose(
    layout: &Layout,
    i: usize,
    stand: usize,
    swap: Option<(usize, usize, f32)>,
    bike: &BuiltBike,
) -> (Vec3, Quat) {
    let hook = |i: usize| {
        layout.hooks.get(i).map_or(layout.stand_bike, |h| {
            h.bike_pose(bike.wheel_radius, bike.wheelbase)
        })
    };
    let on_stand = layout.stand_bike;
    let between = |a: (Vec3, Quat), b: (Vec3, Quat), t: f32| {
        let e = t * t * (3.0 - 2.0 * t);
        let lift = (std::f32::consts::PI * e).sin() * 0.35;
        (a.0.lerp(b.0, e) + Vec3::Y * lift, a.1.slerp(b.1, e))
    };
    match swap {
        Some((from, _, t)) if from == i => between(on_stand, hook(i), t),
        Some((_, to, t)) if to == i => between(hook(i), on_stand, t),
        _ if i == stand => on_stand,
        _ => hook(i),
    }
}

/// The world corners of bike `i`'s box where it is now.
pub fn bike_corners(pose: (Vec3, Quat), bike: &BuiltBike) -> [Vec3; 8] {
    let (lo, hi) = bike.bounds;
    std::array::from_fn(|k| {
        let p = Vec3::new(
            if k & 1 == 0 { lo.x } else { hi.x },
            if k & 2 == 0 { lo.y } else { hi.y },
            if k & 4 == 0 { lo.z } else { hi.z },
        );
        pose.0 + pose.1 * p
    })
}

pub struct WorkshopCorePlugin;

impl Plugin for WorkshopCorePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<WorkshopView>()
            .init_resource::<WorkshopPointer>()
            .init_resource::<WorkshopMarkersDrawn>()
            .init_resource::<BikeModels>();
    }
}

/// The workshop's drawing in `Update` (the app writes [`WorkshopView`]
/// before it, so the markers are placed from this frame's camera).
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct WorkshopDrawSet;

/// Where the part / body markers were drawn this frame (window logical
/// px, the dot's centre; after the UI's layout) and where their anchors
/// project – for the tests: the dot sits on its part.
#[derive(Resource, Debug, Default, Clone, PartialEq)]
pub struct WorkshopMarkersDrawn {
    /// `(hotspot index, drawn centre)`.
    pub drawn: Vec<(usize, Vec2)>,
    /// The anchors' projections (window logical px; `None`: not shown).
    pub projected: Vec<Option<Vec2>>,
    /// The tap targets laid out now (name, rectangle: left, top, width,
    /// height in window logical px; the scene's ‹ Back is "back").
    pub targets: Vec<(String, [f32; 4])>,
    /// The room's focus mark: its name and where it is (window px).
    pub focus: Option<(String, Vec2)>,
    /// The body markers' bones as drawn this frame (the standing rider's
    /// node entities after the transform propagation, each marker's point
    /// on its bone; window logical px, `Region` order): the tests check
    /// every body marker sits on its bone, the rider turned and idling.
    pub bones: Vec<Option<Vec2>>,
}

/// A point of the workshop's 3D view on the window (logical px, origin
/// top left) for a window of `size` logical px – the camera of `view`
/// this frame (its eye, target and field of view, as [`place_camera`]
/// sets them), not last frame's transform. `None`: behind the camera or
/// off the window (a marker there is not drawn).
pub fn view_to_window(view: &WorkshopView, size: Vec2, p: Vec3) -> Option<Vec2> {
    if size.x <= 0.0 || size.y <= 0.0 {
        return None;
    }
    #[allow(deprecated)] // the same matrices as the model's camera::Pose
    let m = Mat4::perspective_rh(view.fov_y, size.x / size.y, 0.05, 100.0)
        * Mat4::look_at_rh(view.eye, view.target, Vec3::Y);
    let c = m * p.extend(1.0);
    if c.w <= 1e-4 {
        return None;
    }
    let n = Vec2::new(c.x / c.w, c.y / c.w);
    let at = Vec2::new((n.x + 1.0) * 0.5 * size.x, (1.0 - n.y) * 0.5 * size.y);
    (at.x >= 0.0 && at.y >= 0.0 && at.x <= size.x && at.y <= size.y).then_some(at)
}

/// The least distance between two markers' centres (window logical px):
/// a dot's 18 px and a margin (spec 14 Phase 4, 4B *Markers apart*; the
/// user, 2026-12-17: "when the buttons are overlaying each other, move
/// them a little further apart, still so that they are marking what they
/// change"). The focused dot (26 px) touches its neighbour at most.
pub const MARKER_SPACING: f32 = 26.0;

/// How far [`spread_markers`] may move a marker from its anchor's
/// projection (window logical px); a thin line joins them past
/// [`MARKER_LEADER_FROM`].
pub const MARKER_MAX_OFFSET: f32 = 90.0;

/// A moved marker's line to its part is drawn from this offset on (the
/// dot's radius: closer, the dot still covers its anchor).
pub const MARKER_LEADER_FROM: f32 = 9.0;

/// The markers moved apart where they overlap (spec 14 Phase 4, 4B
/// *Markers apart*): a small deterministic relaxation in window space –
/// each pair closer than [`MARKER_SPACING`] pushed apart along the line
/// between them (two at the same point: by a fixed angle from their
/// indices), each marker pulled back towards its anchor between the
/// pushes, the last rounds pushes only. The same anchors always give the
/// same places, so the model's hit tests and the drawn dots agree.
/// `None`: not shown (behind the camera, off the window), left as it is.
pub fn spread_markers(anchors: &[Option<Vec2>]) -> Vec<Option<Vec2>> {
    const ROUNDS: usize = 80;
    const PUSH_ONLY: usize = 24;
    const PULL: f32 = 0.08;
    let mut p: Vec<Option<Vec2>> = anchors.to_vec();
    let shown: Vec<usize> = (0..p.len()).filter(|i| p[*i].is_some()).collect();
    if shown.len() < 2 {
        return p;
    }
    for round in 0..ROUNDS {
        for (a, &i) in shown.iter().enumerate() {
            for &j in &shown[a + 1..] {
                let (Some(pi), Some(pj)) = (p[i], p[j]) else {
                    continue;
                };
                let d = pj - pi;
                let len = d.length();
                if len >= MARKER_SPACING {
                    continue;
                }
                let dir = if len > 1e-3 {
                    d / len
                } else {
                    // The golden angle per pair: never two the same way.
                    let a = (i * 7 + j * 3) as f32 * 2.399_963;
                    Vec2::new(a.cos(), a.sin())
                };
                let push = (MARKER_SPACING - len) * 0.5 + 0.01;
                p[i] = Some(pi - dir * push);
                p[j] = Some(pj + dir * push);
            }
        }
        if round < ROUNDS - PUSH_ONLY {
            for &i in &shown {
                if let (Some(at), Some(a)) = (p[i], anchors[i]) {
                    p[i] = Some(at + (a - at) * PULL);
                }
            }
        }
    }
    p
}

/// A window position (logical px) as a UI position (UI px: the UI's area
/// starts at `offset` – the safe area – and `Val::Px` is scaled by
/// `UiScale`). On a phone `UiScale` is 0.75 (`crate::hud_fit`): without
/// the division a marker placed at the anchor's window position was drawn
/// at three quarters of it – towards the top left, off its part (the
/// user's iPhone, 2026-12-01).
pub fn window_to_ui(p: Vec2, offset: Vec2, ui_scale: f32) -> Vec2 {
    (p - offset) / ui_scale.max(0.1)
}

/// The inverse of [`window_to_ui`].
pub fn ui_to_window(p: Vec2, offset: Vec2, ui_scale: f32) -> Vec2 {
    p * ui_scale.max(0.1) + offset
}

/// A marker's dot (hotspot index).
#[derive(Component)]
struct MarkerDot(usize);

/// Something of the scene's UI a finger can tap ("row:3", "swatch:0",
/// "button:1", "prev", "next", "back"): measured for the tests.
#[derive(Component)]
struct TapTarget(String);

/// Draws the workshop.
pub struct WorkshopPlugin;

impl Plugin for WorkshopPlugin {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<WorkshopCorePlugin>() {
            app.add_plugins(WorkshopCorePlugin);
        }
        if !app.is_plugin_added::<crate::thumbs::ThumbnailPlugin>() {
            app.add_plugins(crate::thumbs::ThumbnailPlugin);
        }
        if !app.is_plugin_added::<crate::workshop_decor::WorkshopDecorPlugin>() {
            app.add_plugins(crate::workshop_decor::WorkshopDecorPlugin);
            crate::wall_picture::build::<crate::room_board::Board>(app);
            crate::wall_picture::build::<crate::wall_calendar::Sheet>(app);
        }
        app.add_plugins(crate::workshop_page::WorkshopPagePlugin)
            .init_resource::<Scene>()
            .init_resource::<crate::workshop_strip::TileStripState>()
            // The swiped tile row reads the pointer before the picking
            // turns it into hovers and clicks (4G *A row that swipes*).
            .add_systems(
                PreUpdate,
                crate::workshop_strip::tile_strip_input
                    .after(bevy::input::InputSystems)
                    .before(bevy::picking::PickingSystems::Hover),
            )
            .add_systems(
                Update,
                (
                    open_close,
                    sync_bikes,
                    sync_rider,
                    cycle_lens,
                    sync_helmet_hook,
                    draw_ui,
                    quiet_bars,
                )
                    .chain()
                    .in_set(WorkshopDrawSet),
            )
            .add_systems(PostUpdate, (place_camera, place_mirror, ride_window))
            .add_systems(
                PostUpdate,
                measure_markers
                    .after(bevy::ui::UiSystems::Layout)
                    .after(bevy::transform::TransformSystems::Propagate),
            );
    }
}

/// What tells the room's keys: the hint bar and the ring.
type KeyHints = (Or<(With<HintBar>, With<Markers>)>, Without<FocusLabel>);

/// Neither of them, nor the ring's name.
type NoKeyHints = (Without<HintBar>, Without<Markers>, Without<FocusLabel>);

/// While the loading strip lies over the start room (spec 3.2.8) it has the
/// keys: the hint bar under it, the ring round what the keys chose and its
/// name are not shown. A bar without words is not shown either.
fn quiet_bars(
    menu: Option<Res<crate::menu::MenuView>>,
    view: Option<Res<WorkshopView>>,
    mut hint: Query<(&mut Node, Has<HintBar>), KeyHints>,
    mut label: Query<&mut Node, With<FocusLabel>>,
    mut status: Query<&mut Node, (With<StatusBar>, NoKeyHints)>,
) {
    let strip = menu.is_some_and(|m| m.open && m.strip.is_some());
    let shown = |on: bool| if on { Display::Flex } else { Display::None };
    let (hints, says) = view.map_or((true, true), |v| {
        (
            !v.hint.is_empty(),
            !(v.status.is_empty() && v.hearts.is_empty()),
        )
    });
    for (mut n, bar) in &mut hint {
        let display = shown(!strip && (hints || !bar));
        if n.display != display {
            n.display = display;
        }
    }
    for mut n in &mut status {
        let display = shown(says);
        if n.display != display {
            n.display = display;
        }
    }
    if strip {
        for mut n in &mut label {
            if n.display != Display::None {
                n.display = Display::None;
            }
        }
    }
}

/// The open scene's entities.
#[derive(Resource, Default)]
struct Scene {
    open: bool,
    /// The number of bikes the room was built for (its hooks; a bike
    /// bought or sold at the bench rebuilds it, spec 4D).
    built_for: usize,
    camera: Option<Entity>,
    root: Option<Entity>,
    ui: Option<Entity>,
    image: Option<Handle<Image>>,
    /// UI roots of the ride hidden while open, with their visibility,
    /// and the HUD switch (the HUD sets its panels' visibility itself).
    hidden: Vec<(Entity, Visibility)>,
    hud_was: Option<bool>,
    /// Spawned bikes: (key, paint, entity, the model's node entities).
    bikes: Vec<Option<SpawnedBike>>,
    /// The rider of the changing corner.
    rider: Option<ShownRider>,
    /// The mirror's camera, and its picture on the glass (mesh, material).
    mirror_cam: Option<Entity>,
    mirror_quad: Option<(Handle<Mesh>, Handle<StandardMaterial>)>,
    /// Gear materials by surface (spec §14 Phase 8 T6).
    materials: HashMap<Vec<u32>, Handle<GearMaterial>>,
    meshes: HashMap<usize, NodeMeshes>,
    /// The close levels of the bikes shown on the stand (the realism
    /// plan's bikes, BK1), by their built bike: built when a bike first
    /// stands there; and which spawned bike shows its close level.
    close: HashMap<usize, Arc<(Model, NodeMeshes)>>,
    close_shown: Vec<bool>,
    since_frame: f32,
}

/// A spawned bike: (key, paint, entity, the model's node entities).
type SpawnedBike = (BikeKey, Rgb, Entity, Vec<Entity>);
/// A model's meshes on the GPU: `(mesh, material index)` per node.
pub(crate) type NodeMeshes = Vec<Vec<(Handle<Mesh>, usize)>>;
/// The ride's UI roots (hidden while the workshop is open).
type RideUiRoots<'w, 's> = Query<
    'w,
    's,
    (Entity, &'static Visibility),
    (
        With<Node>,
        Without<ChildOf>,
        Without<WorkshopUi>,
        Without<KeepInWorkshop>,
    ),
>;

/// A UI root that stays visible while the workshop is open (the workshop
/// app's version line); every other root of the ride hides.
#[derive(Component)]
pub struct KeepInWorkshop;

#[derive(Component)]
struct WorkshopUi;
#[derive(Component)]
struct StatusText;
#[derive(Component)]
struct HeartsText;
#[derive(Component)]
struct HintText;
/// The bar [`HintText`] stands in.
#[derive(Component)]
struct HintBar;
/// The bar [`StatusText`] and [`HeartsText`] stand in.
#[derive(Component)]
struct StatusBar;
#[derive(Component)]
struct CaptionText;
#[derive(Component)]
struct CaptionSpan;
#[derive(Component)]
struct RideWindow;
#[derive(Component)]
struct Cards;
#[derive(Component)]
struct Markers;
/// The focused marker's label: one node kept for the scene and moved, not
/// rebuilt every frame (spec 4C *No flicker*: on an iPhone the label
/// rebuilt with the markers each frame showed as an empty dark box that
/// came and went, its text not laid out yet).
#[derive(Component)]
struct FocusLabel;
#[derive(Component)]
struct FocusLabelText;
#[derive(Component)]
struct Panel;
#[derive(Component)]
struct DialogBox;
#[derive(Component)]
struct BackButton;
/// The dressing room's "‹ Workshop" at the left edge.
#[derive(Component)]
struct ToWorkshopButton;

/// The stand's and the room's "Dressing room ›" at the right edge.
#[derive(Component)]
struct ToDressingButton;

/// The garage door's "Go Ride! 🚴🏻" at the top left.
#[derive(Component)]
struct GoRideButton;

/// The mirror's image at most this tall on WebGL 2 (px; a phone: spec 4C
/// *The phone's memory budget*) and elsewhere: half the window's height
/// up to this.
pub const MIRROR_MAX_GL: u32 = 480;
pub const MIRROR_MAX: u32 = 1080;

/// The mirror image's height for a window `window_h` px tall.
pub fn mirror_height(window_h: u32, on_gl: bool) -> u32 {
    let cap = if on_gl { MIRROR_MAX_GL } else { MIRROR_MAX };
    (window_h / 2).clamp(64, cap)
}

/// The MSAA of the scene's camera and of the mirror's: the preset's (a
/// phone's Low: none), none at all on WebGL 2 (the workshop app's phone
/// memory, 4Q: 4× colour and depth at an iPhone's canvas were 165 MB; the
/// mirror's reflection at half size costs as much again).
pub fn scene_msaa(
    preset: Option<bevy::render::view::Msaa>,
    on_gl: bool,
) -> (bevy::render::view::Msaa, bevy::render::view::Msaa) {
    use bevy::render::view::Msaa;
    if on_gl {
        return (Msaa::Off, Msaa::Off);
    }
    let scene = preset.unwrap_or_default();
    (scene, scene)
}

/// The light clusters of the scene's cameras: on WebGL 2 one cluster for
/// the whole view (`None`: Bevy's default elsewhere). WebGL 2 has no
/// storage buffers, so the clusters' light lists share one uniform array
/// of 16 384 entries; the room's 13 – 16 lights reach 8 – 14 m and lie in
/// nearly every cluster of Bevy's grid, the array overflowed and Bevy
/// dropped lights in parts of the picture ("Clusterable object index
/// lists are full", every frame). One cluster holds each light once.
pub fn scene_clusters(on_gl: bool) -> Option<bevy::light::cluster::ClusterConfig> {
    on_gl.then_some(bevy::light::cluster::ClusterConfig::Single)
}

/// The dressing room's way to the room's overview: its label.
pub const TO_WORKSHOP: &str = "‹ Workshop";
/// The stand's and the room's way to the dressing room: its label (the
/// app has no German texts yet; *Umkleide ›* comes with the translations).
pub const TO_DRESSING: &str = "Dressing room ›";
/// The garage door's way out of the workshop into the ride: its label
/// (the user, 2026-12-05; spec 4C *Go Ride*). The bicyclist with the
/// light skin tone is drawn from the bundled emoji font
/// (`crate::font::EMOJI_FONT`).
pub const GO_RIDE: &str = "Go Ride! 🚴🏻";
/// Where the door's "Go Ride! 🚴🏻" sign hangs (world): on the room's
/// roller-shutter door, in its upper part (the user, 2026-12-07: the ride
/// button belongs on the exit door of the room).
pub fn go_ride_sign(layout: &ocw_assets::workshop::Layout) -> Vec3 {
    let (c, size) = layout.shutter;
    Vec3::new(c.x, c.y + size.y * 0.15, c.z)
}

/// Where the sign hangs when the door is not in the picture (logical px,
/// its middle): at the left edge, a quarter down – clear of the top left
/// corner (the account page's back button), the hearts and the edge
/// buttons.
pub fn go_ride_dock(size: Vec2) -> Vec2 {
    Vec2::new(size.x * 0.02 + 110.0, size.y * 0.28)
}

/// The garage door's roller-shutter grey, its slats a little lighter.
const DOOR_GREY: Color = Color::srgba(0.30, 0.33, 0.36, 0.95);
const DOOR_SLAT: Color = Color::srgba(0.46, 0.49, 0.52, 0.9);

fn mesh_of(p: &Primitive) -> Mesh {
    let mut m = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    m.insert_attribute(Mesh::ATTRIBUTE_POSITION, p.positions.clone());
    m.insert_attribute(Mesh::ATTRIBUTE_NORMAL, p.normals.clone());
    m.insert_indices(Indices::U32(p.indices.clone()));
    m
}

fn layer() -> RenderLayers {
    RenderLayers::layer(LAYER)
}

/// Despawns the open scene and gives the ride back its window and UI.
fn close_scene(
    commands: &mut Commands,
    scene: &mut Scene,
    world_cams: &mut Query<(Entity, &mut Camera, &mut RenderTarget), With<FollowCamera>>,
) {
    despawn_scene(commands, scene);
    for (e, v) in scene.hidden.drain(..) {
        if let Ok(mut c) = commands.get_entity(e) {
            c.insert(v);
        }
    }
    for (_, mut cam, mut target) in world_cams.iter_mut() {
        *target = RenderTarget::Window(WindowRef::Primary);
        cam.is_active = true;
    }
}

/// Despawns the scene's cameras, room, bikes, rider and UI.
fn despawn_scene(commands: &mut Commands, scene: &mut Scene) {
    for e in [
        scene.camera.take(),
        scene.root.take(),
        scene.ui.take(),
        scene.mirror_cam.take(),
    ]
    .into_iter()
    .flatten()
    {
        commands.entity(e).despawn();
    }
    scene.rider = None;
    scene.bikes.clear();
    scene.close_shown.clear();
    scene.close.clear();
}

#[allow(clippy::too_many_arguments)] // a Bevy system: one parameter per resource
fn open_close(
    mut commands: Commands,
    view: Res<WorkshopView>,
    mut scene: ResMut<Scene>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut images: ResMut<Assets<Image>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    roots: RideUiRoots,
    mut world_cams: Query<(Entity, &mut Camera, &mut RenderTarget), With<FollowCamera>>,
    mut hud: Option<ResMut<crate::hud::ShowHud>>,
    gl: Option<Res<crate::webgl::OnWebGl>>,
    quality: Option<Res<crate::quality::RenderQuality>>,
) {
    // The offscreen targets in the canvas's format on WebGL 2.
    let on_gl = gl.is_some_and(|g| g.0);
    let target = crate::webgl::target_format(on_gl);
    // The scene's cameras take the preset's MSAA (a phone's Low: none –
    // before v8.13 always 4×, colour and depth at four samples each).
    let msaa = scene_msaa(quality.as_deref().map(|q| q.0.msaa()), on_gl);
    // A bike bought or sold while open: the room again with its hooks (as
    // if closed and opened at once; spec 4D).
    let rebuild = view.open && scene.open && scene.built_for != view.bikes.len();
    if view.open == scene.open && !rebuild {
        return;
    }
    if rebuild {
        // The ride's UI stays hidden and the HUD off meanwhile.
        despawn_scene(&mut commands, &mut scene);
    }
    scene.open = view.open;
    if let Some(h) = hud.as_mut().filter(|_| !rebuild) {
        if view.open {
            scene.hud_was = Some(h.0);
            h.0 = false;
        } else if let Some(was) = scene.hud_was.take() {
            h.0 = was;
        }
    }
    if !view.open {
        close_scene(&mut commands, &mut scene, &mut world_cams);
        return;
    }
    scene.built_for = view.bikes.len();
    // The ride window: the world camera into a small image.
    let (w, h) = windows
        .iter()
        .next()
        .map_or((1280, 720), |w| (w.physical_width(), w.physical_height()));
    let image = images.add(Image::new_target_texture(
        (w / 4).max(64),
        (h / 4).max(36),
        target,
        None,
    ));
    scene.image = Some(image.clone());
    for (_, mut cam, mut target) in &mut world_cams {
        *target = RenderTarget::Image(image.clone().into());
        cam.is_active = view.ride_window;
    }
    // The ride's overlays hide (on a rebuild they are hidden already).
    if !rebuild {
        scene.hidden = roots.iter().map(|(e, v)| (e, *v)).collect();
        for (e, _) in &scene.hidden {
            commands.entity(*e).insert(Visibility::Hidden);
        }
    }
    let layout = ocw_assets::workshop::layout(view.bikes.len());
    let camera = commands
        .spawn((
            Camera3d::default(),
            Camera {
                order: 1,
                clear_color: ClearColorConfig::Custom(Color::srgb(0.12, 0.11, 0.10)),
                ..default()
            },
            Projection::Perspective(PerspectiveProjection {
                fov: view.fov_y,
                ..default()
            }),
            Transform::from_translation(view.eye).looking_at(view.target, Vec3::Y),
            AmbientLight {
                color: Color::srgb(1.0, 0.93, 0.85),
                brightness: ROOM_AMBIENT,
                ..default()
            },
            bevy::camera::Exposure { ev100: 7.5 },
            bevy::ui::IsDefaultUiCamera,
            RenderLayers::from_layers(&[LAYER, MIRROR_LAYER]),
            msaa.0,
        ))
        .id();
    if let Some(c) = scene_clusters(on_gl) {
        commands.entity(camera).insert(c);
    }
    scene.camera = Some(camera);
    let layout_m = ocw_assets::workshop::layout(view.bikes.len());
    if view.mirror {
        // The mirror (spec 4C): a second camera at half resolution.
        let (glass, half) = layout_m.mirror_glass();
        let mh = mirror_height(h, on_gl);
        let mw = ((mh as f32) * half.x / half.y).round().max(32.0) as u32;
        let mimage = images.add(Image::new_target_texture(mw, mh, target, None));
        let mcam = commands
            .spawn((
                Camera3d::default(),
                Camera {
                    order: 0,
                    clear_color: ClearColorConfig::Custom(Color::srgb(0.12, 0.11, 0.10)),
                    ..default()
                },
                RenderTarget::Image(mimage.clone().into()),
                Projection::Perspective(PerspectiveProjection::default()),
                Transform::default(),
                AmbientLight {
                    color: Color::srgb(1.0, 0.93, 0.85),
                    brightness: ROOM_AMBIENT,
                    ..default()
                },
                bevy::camera::Exposure { ev100: 7.5 },
                layer(),
                msaa.1,
            ))
            .id();
        if let Some(c) = scene_clusters(on_gl) {
            commands.entity(mcam).insert(c);
        }
        scene.mirror_cam = Some(mcam);
        let quad = materials.add(StandardMaterial {
            base_color_texture: Some(mimage),
            unlit: true,
            cull_mode: None,
            ..default()
        });
        scene.mirror_quad = Some((meshes.add(mirror_mesh(glass, half)), quad));
    }
    // The room.
    // The room from its piece files (spec 15M), merged per group and
    // material: drawn as one mesh per material and group, as before the
    // pieces were files (as separate pieces the mirror camera's
    // reflection lost the far wall).
    let room = ocw_assets::workshop::room_merged(&layout);
    let root = commands
        .spawn((Transform::default(), Visibility::default(), layer()))
        .id();
    let mut mats: Vec<Handle<StandardMaterial>> = Vec::new();
    for m in &room.materials {
        let c = if m.name == "wall" {
            // The walls are the logos' dark navy (v9.49).
            let w = ocw_assets::posters::LOGO_WALL;
            Color::srgb_u8((w >> 16) as u8, (w >> 8) as u8, w as u8)
        } else {
            Color::linear_rgba(m.color[0], m.color[1], m.color[2], m.color[3])
        };
        let glow = matches!(m.name.as_str(), "lamp" | "window_glass");
        mats.push(materials.add(StandardMaterial {
            base_color: c,
            metallic: m.metallic,
            perceptual_roughness: m.roughness,
            emissive: if glow {
                LinearRgba::from(c) * 6.0
            } else {
                LinearRgba::BLACK
            },
            ..default()
        }));
    }
    // The oak floor (4O *The oak floor*) in place of the concrete slab:
    // a phone (WebGL 2, Low) takes only the colour map, from 512².
    let small = on_gl
        || quality
            .as_deref()
            .is_some_and(|q| q.0.level == crate::quality::QualityLevel::Low);
    crate::workshop_floor::spawn(
        &mut commands,
        root,
        &layout,
        small,
        on_gl,
        &mut meshes,
        &mut materials,
        &mut images,
        layer(),
    );
    let mut nodes: Vec<Entity> = Vec::new();
    for n in &room.nodes {
        let parent = n.parent.map_or(root, |p| nodes[p]);
        let e = commands
            .spawn((
                Transform {
                    translation: n.translation,
                    rotation: n.rotation,
                    scale: n.scale,
                },
                Visibility::default(),
                ChildOf(parent),
                layer(),
            ))
            .id();
        for p in n
            .primitives
            .iter()
            .filter(|p| !crate::workshop_floor::replaced(&n.name, &room.materials[p.material].name))
        {
            commands.spawn((
                Mesh3d(meshes.add(mesh_of(p))),
                MeshMaterial3d(mats[p.material].clone()),
                ChildOf(e),
                layer(),
            ));
        }
        nodes.push(e);
    }
    // Warm interior light: one shadow-casting spot over the stand, fills.
    commands.spawn((
        SpotLight {
            intensity: STAND_SPOT,
            range: 12.0,
            outer_angle: 0.62,
            inner_angle: 0.3,
            shadow_maps_enabled: true,
            color: Color::srgb(1.0, 0.9, 0.78),
            ..default()
        },
        Transform::from_translation(layout.spot).looking_at(layout.stand_bike.0, Vec3::Z),
        ChildOf(root),
        layer(),
    ));
    for f in &layout.fills {
        commands.spawn((
            PointLight {
                intensity: ROOM_FILL,
                range: 14.0,
                color: Color::srgb(1.0, 0.88, 0.74),
                shadow_maps_enabled: false,
                ..default()
            },
            Transform::from_translation(*f),
            ChildOf(root),
            layer(),
        ));
    }
    // A warm-white spot from above on every displayed bike (no shadows),
    // so the bikes stand out of the dimmer room (v9.49).
    for h in layout.hooks.iter().take(HOOK_SPOTS) {
        let bike = h.bike.0;
        commands.spawn((
            SpotLight {
                intensity: HOOK_SPOT,
                range: 8.0,
                outer_angle: 0.42,
                inner_angle: 0.2,
                shadow_maps_enabled: false,
                color: Color::srgb(1.0, 0.94, 0.84),
                ..default()
            },
            Transform::from_translation(Vec3::new(
                h.hook.x,
                ocw_assets::workshop::CEILING_Y - 0.12,
                h.hook.z + 1.5,
            ))
            .looking_at(bike, Vec3::Y),
            ChildOf(root),
            layer(),
        ));
    }
    // The start room's wall opposite the bikes: a light over each of its
    // three places.
    if view.wall_lights {
        for (at, to) in layout.wall_lights() {
            commands.spawn((
                WallLight,
                SpotLight {
                    intensity: WALL_SPOT,
                    range: 8.0,
                    outer_angle: 0.6,
                    inner_angle: 0.35,
                    shadow_maps_enabled: false,
                    color: Color::srgb(1.0, 0.96, 0.9),
                    ..default()
                },
                Transform::from_translation(at).looking_at(to, Vec3::Y),
                ChildOf(root),
                layer(),
            ));
        }
    }
    if let Some((mesh, mat)) = scene.mirror_quad.take() {
        commands.spawn((
            Mesh3d(mesh),
            MeshMaterial3d(mat),
            ChildOf(root),
            RenderLayers::layer(MIRROR_LAYER),
        ));
    }
    scene.root = Some(root);
    scene.bikes = vec![None; view.bikes.len()];
    scene.ui = Some(spawn_ui(&mut commands, image));
}

/// The room's ambient light (v9.49: a quarter of before, so the bikes'
/// spots read).
const ROOM_AMBIENT: f32 = 60.0;
/// A fill point light's intensity (v9.49: 160 000 before).
const ROOM_FILL: f32 = 40_000.0;
/// The shadow-casting spot over the stand (a narrower cone since v9.49).
const STAND_SPOT: f32 = 900_000.0;
/// One spot per displayed bike (at most this many, from the left).
const HOOK_SPOTS: usize = 12;
const HOOK_SPOT: f32 = 480_000.0;
/// One spot per place on the start room's wall.
const WALL_SPOT: f32 = 75_000.0;

/// A light over a place on the start room's wall (tests).
#[derive(Component)]
pub struct WallLight;

fn spawn_ui(commands: &mut Commands, image: Handle<Image>) -> Entity {
    let font = |vh: f32| TextFont {
        font_size: FontSize::VMin(vh),
        ..default()
    };
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                width: percent(100),
                height: percent(100),
                ..default()
            },
            GlobalZIndex(50),
            WorkshopUi,
        ))
        .with_children(|root| {
            // Bike cards and hotspot markers, placed every frame.
            root.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    width: percent(100),
                    height: percent(100),
                    ..default()
                },
                Cards,
            ));
            root.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    width: percent(100),
                    height: percent(100),
                    ..default()
                },
                Markers,
            ));
            // The focused marker's label (moved every frame, never rebuilt).
            root.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    padding: UiRect::axes(px(10.0), px(5.0)),
                    border_radius: BorderRadius::all(px(6.0)),
                    display: Display::None,
                    ..default()
                },
                BackgroundColor(Color::srgba(0.02, 0.03, 0.05, 0.85)),
                FocusLabel,
                TapTarget("label".to_string()),
                Pickable::IGNORE,
                children![(
                    Text::new(""),
                    crate::font::heading(FontSize::VMin(2.6)),
                    TextColor(Color::WHITE),
                    FocusLabelText,
                    Pickable::IGNORE,
                )],
            ));
            // The status strip: the hearts, top right (no ride status line
            // in the workshop, v7.96).
            root.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    top: vh(1.5),
                    right: vw(2.0),
                    justify_content: JustifyContent::FlexEnd,
                    align_items: AlignItems::Center,
                    column_gap: vh(3.0),
                    padding: UiRect::axes(vh(1.5), vh(0.8)),
                    border_radius: BorderRadius::all(vh(1.0)),
                    ..default()
                },
                BackgroundColor(Color::srgba(0.02, 0.03, 0.05, 0.7)),
                StatusBar,
            ))
            .with_children(|s| {
                s.spawn((
                    Text::new("Workshop"),
                    font(2.4),
                    TextColor(Color::WHITE),
                    StatusText,
                ));
                s.spawn((
                    Text::new(""),
                    font(3.6),
                    TextColor(Color::srgb(1.0, 0.45, 0.55)),
                    HeartsText,
                    TextLayout::no_wrap(),
                ));
            });
            // The ride window.
            root.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    top: vh(8.5),
                    right: vw(2.0),
                    width: vw(RIDE_WINDOW_VW),
                    aspect_ratio: Some(16.0 / 9.0),
                    border: UiRect::all(vh(0.3)),
                    border_radius: BorderRadius::all(vh(0.8)),
                    ..default()
                },
                BorderColor::all(Color::srgba(1.0, 1.0, 1.0, 0.5)),
                ImageNode::new(image),
                RideWindow,
            ));
            // Caption (bench, mirror, messages).
            root.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    bottom: vh(9.0),
                    left: vw(4.0),
                    max_width: vw(55.0),
                    padding: UiRect::axes(vh(1.6), vh(1.0)),
                    border_radius: BorderRadius::all(vh(1.0)),
                    display: Display::None,
                    ..default()
                },
                BackgroundColor(Color::srgba(0.02, 0.03, 0.05, 0.8)),
                children![(
                    Text::new(""),
                    font(3.0),
                    TextColor(Color::WHITE),
                    CaptionSpan
                )],
                CaptionText,
            ));
            // The picker panel on the right.
            root.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    top: vh(8.5),
                    bottom: vh(8.0),
                    right: vw(1.5),
                    width: vw(40.0),
                    padding: UiRect::axes(vh(2.0), vh(1.6)),
                    flex_direction: FlexDirection::Column,
                    row_gap: vh(0.6),
                    border: UiRect::all(vh(0.3)),
                    border_radius: BorderRadius::all(vh(1.4)),
                    display: Display::None,
                    overflow: Overflow::clip(),
                    ..default()
                },
                BackgroundColor(Color::srgba(0.02, 0.03, 0.05, 0.9)),
                BorderColor::all(Color::srgba(1.0, 1.0, 1.0, 0.25)),
                Panel,
            ));
            // The dialog.
            root.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    width: percent(100),
                    height: percent(100),
                    justify_content: JustifyContent::Center,
                    align_items: AlignItems::Center,
                    display: Display::None,
                    ..default()
                },
                BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.45)),
                GlobalZIndex(60),
                DialogBox,
            ));
            // The hint bar.
            root.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    bottom: vh(1.5),
                    left: vw(2.0),
                    right: vw(2.0),
                    justify_content: JustifyContent::Center,
                    padding: UiRect::axes(vh(1.5), vh(0.7)),
                    border_radius: BorderRadius::all(vh(1.0)),
                    ..default()
                },
                BackgroundColor(Color::srgba(0.02, 0.03, 0.05, 0.7)),
                HintBar,
                children![(
                    Text::new(""),
                    font(3.0),
                    TextColor(Color::srgb(0.85, 0.87, 0.9)),
                    HintText
                )],
            ));
            // Touch mode: the Back button (top left).
            root.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    top: vh(8.5),
                    left: vw(2.0),
                    min_width: px(96),
                    min_height: px(56),
                    padding: UiRect::axes(vh(2.0), vh(1.0)),
                    justify_content: JustifyContent::Center,
                    align_items: AlignItems::Center,
                    border_radius: BorderRadius::all(vh(1.0)),
                    display: Display::None,
                    ..default()
                },
                BackgroundColor(Color::srgba(0.02, 0.03, 0.05, 0.85)),
                children![(Text::new("‹ Back"), font(3.4), TextColor(Color::WHITE))],
                BackButton,
                TapTarget("back".to_string()),
            ))
            .observe(
                |click: On<PointerClick>, mut pointer: ResMut<WorkshopPointer>| {
                    if click.button == PointerButton::Primary {
                        pointer.0.push(WorkshopPointerEvent::Back);
                    }
                },
            );
            // The dressing room: "‹ Workshop" at the left edge, vertically
            // centred – clear of the page's Back to my account and the
            // hearts at the top (the user's iPhone, 2026-12-02: "add a
            // clickable arrow on the left side that says < workshop"). 64
            // UI px tall: 48 pt with a phone's `UiScale` of 0.75.
            root.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    top: percent(50),
                    margin: UiRect::top(px(-32)),
                    left: px(0),
                    min_height: px(64),
                    padding: UiRect::new(px(14), px(20), px(6), px(6)),
                    justify_content: JustifyContent::Center,
                    align_items: AlignItems::Center,
                    border: UiRect::new(px(0), px(3), px(3), px(3)),
                    border_radius: BorderRadius::right(px(16)),
                    display: Display::None,
                    ..default()
                },
                BackgroundColor(Color::srgba(0.02, 0.03, 0.05, 0.85)),
                BorderColor::all(Color::srgba(0.35, 0.85, 1.0, 0.9)),
                children![(
                    Text::new(TO_WORKSHOP),
                    crate::font::heading(FontSize::Px(26.0)),
                    TextColor(Color::WHITE)
                )],
                ToWorkshopButton,
                TapTarget("workshop".to_string()),
            ))
            .observe(
                |click: On<PointerClick>, mut pointer: ResMut<WorkshopPointer>| {
                    if click.button == PointerButton::Primary {
                        pointer.0.push(WorkshopPointerEvent::ToWorkshop);
                    }
                },
            );
            // The stand and the room: "Dressing room ›" at the right edge,
            // vertically centred – the mirror image of "‹ Workshop" (the
            // user's iPhone, 2026-12-02: "similar to the workshop switch
            // arrow, make one for the dressing room to go there from the
            // bike stand"). 64 UI px tall: 48 pt with a phone's `UiScale`.
            root.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    top: percent(50),
                    margin: UiRect::top(px(-32)),
                    right: px(0),
                    min_height: px(64),
                    padding: UiRect::new(px(20), px(14), px(6), px(6)),
                    justify_content: JustifyContent::Center,
                    align_items: AlignItems::Center,
                    border: UiRect::new(px(3), px(0), px(3), px(3)),
                    border_radius: BorderRadius::left(px(16)),
                    display: Display::None,
                    ..default()
                },
                BackgroundColor(Color::srgba(0.02, 0.03, 0.05, 0.85)),
                BorderColor::all(Color::srgba(0.35, 0.85, 1.0, 0.9)),
                children![(
                    Text::new(TO_DRESSING),
                    crate::font::heading(FontSize::Px(26.0)),
                    TextColor(Color::WHITE)
                )],
                ToDressingButton,
                TapTarget("dressing".to_string()),
            ))
            .observe(
                |click: On<PointerClick>, mut pointer: ResMut<WorkshopPointer>| {
                    if click.button == PointerButton::Primary {
                        pointer.0.push(WorkshopPointerEvent::ToDressing);
                    }
                },
            );
            // The garage door's "Go Ride! 🚴🏻" (the user, 2026-12-05: 'Add
            // a new button on the garage door "Go Ride! 🚴🏻"'): a small
            // roller-shutter door – grey slats under the label – at the
            // top left, in the hearts' row; out of the workshop into the
            // ride. 56 UI px tall (42 pt with a phone's `UiScale`).
            root.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    top: vh(1.5),
                    left: vw(2.0),
                    min_height: px(56),
                    min_width: px(200),
                    padding: UiRect::axes(px(18), px(6)),
                    justify_content: JustifyContent::Center,
                    align_items: AlignItems::Center,
                    border: UiRect::all(px(3)),
                    border_radius: BorderRadius::top(px(10)),
                    overflow: Overflow::clip(),
                    display: Display::None,
                    ..default()
                },
                BackgroundColor(DOOR_GREY),
                BorderColor::all(Color::srgba(0.35, 0.85, 1.0, 0.9)),
                GoRideButton,
                TapTarget("ride".to_string()),
            ))
            .with_children(|door| {
                // The shutter's slats behind the label.
                door.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        left: px(0),
                        right: px(0),
                        top: px(0),
                        bottom: px(0),
                        flex_direction: FlexDirection::Column,
                        justify_content: JustifyContent::SpaceEvenly,
                        ..default()
                    },
                    Pickable::IGNORE,
                ))
                .with_children(|slats| {
                    for _ in 0..5 {
                        slats.spawn((
                            Node {
                                width: percent(100),
                                height: px(2),
                                ..default()
                            },
                            BackgroundColor(DOOR_SLAT),
                            Pickable::IGNORE,
                        ));
                    }
                });
                door.spawn((
                    Text::new(GO_RIDE),
                    crate::font::heading(FontSize::Px(26.0)),
                    TextColor(Color::WHITE),
                    TextShadow::default(),
                    Pickable::IGNORE,
                ));
            })
            .observe(
                |click: On<PointerClick>, mut pointer: ResMut<WorkshopPointer>| {
                    if click.button == PointerButton::Primary {
                        pointer.0.push(WorkshopPointerEvent::GoRide);
                    }
                },
            );
        })
        .id()
}

/// A built bike's (or the rider's) meshes on the GPU, per node, with the
/// gear shader's rest coordinates (spec §14 Phase 8 T6).
pub(crate) fn upload(model: &Model, meshes: &mut Assets<Mesh>, rider: bool) -> NodeMeshes {
    model
        .nodes
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let (rest, region) = gear::rest_frame(model, i, rider);
            n.primitives
                .iter()
                .map(|p| (meshes.add(gear::gear_mesh(p, rest, region)), p.material))
                .collect()
        })
        .collect()
}

/// The gear material of a part (spec §14 Phase 8 T6): its kind from slot
/// and node, its colours from `colours`; the light set's lenses glow.
pub(crate) fn part_material(
    cache: &mut HashMap<Vec<u32>, Handle<GearMaterial>>,
    materials: &mut Assets<GearMaterial>,
    slot: &str,
    node: &str,
    model_color: [f32; 4],
    colours: &crate::riders::AvatarColours,
) -> Handle<GearMaterial> {
    let glow = slot.starts_with("light_");
    let s = gear::surface(slot, node, model_color, colours);
    cache
        .entry(s.key(glow))
        .or_insert_with(|| materials.add(s.material(glow)))
        .clone()
}

/// The colours of a bike in `paint` (the parts keep the model's).
pub(crate) fn bike_colours(paint: Rgb) -> crate::riders::AvatarColours {
    let look = ocw_core::RiderLook {
        frame: paint,
        ..Default::default()
    };
    crate::riders::avatar_colours(ocw_core::RiderId(0), true, Some(&look))
}

#[allow(clippy::too_many_arguments)] // a Bevy system: one parameter per resource
fn sync_bikes(
    mut commands: Commands,
    view: Res<WorkshopView>,
    models: Res<BikeModels>,
    mut scene: ResMut<Scene>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<GearMaterial>>,
    mut transforms: Query<&mut Transform>,
) {
    if !view.open || scene.root.is_none() {
        return;
    }
    let layout = ocw_assets::workshop::layout(view.bikes.len());
    let root = scene.root.expect("open");
    scene.bikes.resize(view.bikes.len(), None);
    scene.close_shown.resize(view.bikes.len(), false);
    for (i, b) in view.bikes.iter().enumerate() {
        let built = models.get(b.profile, &b.variants);
        let mut key_variants = b.variants.clone();
        key_variants.sort();
        key_variants.dedup();
        let key = (b.profile, key_variants);
        let paint = b.paint.unwrap_or(view.frame);
        let pose = bike_pose(&layout, i, view.stand, view.swap, &built);
        // The bike on the stand is looked at from an arm's length: its
        // close level; the bikes on the wall their group level.
        let close = i == view.stand;
        let current = scene.bikes[i].as_ref();
        let fresh = current.is_none_or(|(k, p, _, _)| *k != key || *p != paint)
            || scene.close_shown[i] != close;
        if fresh {
            if let Some((_, _, e, _)) = scene.bikes[i].take() {
                commands.entity(e).despawn();
            }
            let model = &built.model;
            let ptr = Arc::as_ptr(&built) as usize;
            let handles = scene
                .meshes
                .entry(ptr)
                .or_insert_with(|| upload(model, &mut meshes, false))
                .clone();
            let close_level = close.then(|| {
                scene
                    .close
                    .entry(ptr)
                    .or_insert_with(|| {
                        let ids: Vec<&str> = key.1.iter().map(String::as_str).collect();
                        let m = ocw_assets::bikes::build_close(
                            key.0,
                            ocw_assets::shipped::rider_model(),
                            &ids,
                        );
                        let handles = upload(&m, &mut meshes, false);
                        Arc::new((m, handles))
                    })
                    .clone()
            });
            scene.close_shown[i] = close;
            let colours = bike_colours(paint);
            let bike = commands
                .spawn((
                    Transform::from_translation(pose.0).with_rotation(pose.1),
                    Visibility::default(),
                    ChildOf(root),
                    layer(),
                ))
                .id();
            let far = model.node(bike_nodes::LOD1);
            let mut ents: Vec<Entity> = Vec::new();
            for (n, node) in model.nodes.iter().enumerate() {
                let parent = node.parent.map_or(bike, |p| ents[p]);
                let e = commands
                    .spawn((
                        Transform {
                            translation: node.translation,
                            rotation: node.rotation,
                            scale: node.scale,
                        },
                        if far.is_some_and(|f| model.is_below(n, f)) {
                            Visibility::Hidden
                        } else {
                            Visibility::Inherited
                        },
                        ChildOf(parent),
                        layer(),
                    ))
                    .id();
                // The node's close level (`close_<node>` of the close
                // model) in place of its group meshes, where it has one.
                let replaced = close_level.as_deref().and_then(|(cm, ch)| {
                    let k = cm.node(&ocw_assets::model::close_name(&node.name))?;
                    (!ch[k].is_empty()).then_some((cm, k, &ch[k]))
                });
                let (from, list, under) = match replaced {
                    Some((cm, k, list)) => {
                        let c = &cm.nodes[k];
                        let under = commands
                            .spawn((
                                Transform {
                                    translation: c.translation,
                                    rotation: c.rotation,
                                    scale: c.scale,
                                },
                                Visibility::Inherited,
                                ChildOf(e),
                                layer(),
                            ))
                            .id();
                        (cm, list, under)
                    }
                    None => (model, &handles[n], e),
                };
                for (mesh, mat) in list {
                    let m = &from.materials[*mat];
                    let material = part_material(
                        &mut scene.materials,
                        &mut materials,
                        &m.name,
                        &node.name,
                        m.color,
                        &colours,
                    );
                    commands.spawn((
                        Mesh3d(mesh.clone()),
                        MeshMaterial3d(material),
                        ChildOf(under),
                        layer(),
                    ));
                }
                ents.push(e);
            }
            scene.bikes[i] = Some((key, paint, bike, ents));
        } else if let Some((_, _, e, _)) = current
            && let Ok(mut t) = transforms.get_mut(*e)
        {
            t.translation = pose.0;
            t.rotation = pose.1;
        }
    }
}

fn place_camera(
    view: Res<WorkshopView>,
    scene: Res<Scene>,
    mut cams: Query<(&mut Transform, &mut Projection)>,
) {
    let Some(cam) = scene.camera else { return };
    if let Ok((mut t, mut p)) = cams.get_mut(cam) {
        *t = Transform::from_translation(view.eye).looking_at(view.target, Vec3::Y);
        if let Projection::Perspective(pp) = &mut *p
            && pp.fov != view.fov_y
        {
            pp.fov = view.fov_y;
        }
    }
}

/// Where the markers' dots were laid out (window logical px) – after the
/// UI's layout, so a test sees what the rider sees.
fn measure_markers(
    view: Res<WorkshopView>,
    dots: Query<(&MarkerDot, &ComputedNode, &UiGlobalTransform)>,
    taps: Query<(
        &TapTarget,
        &ComputedNode,
        &UiGlobalTransform,
        &InheritedVisibility,
    )>,
    windows: Query<&Window, With<PrimaryWindow>>,
    safe: Option<Res<crate::safe_area::SafeArea>>,
    mut drawn: ResMut<WorkshopMarkersDrawn>,
    (scene, globals): (Res<Scene>, Query<&GlobalTransform>),
) {
    if !view.open {
        if !drawn.drawn.is_empty() || !drawn.projected.is_empty() || !drawn.targets.is_empty() {
            *drawn = WorkshopMarkersDrawn::default();
        }
        return;
    }
    let Ok(w) = windows.single() else { return };
    let offset = crate::safe_area::ui_offset(Some(w), safe.as_deref());
    let s = w.scale_factor().max(0.1);
    let mut out: Vec<(usize, Vec2)> = dots
        .iter()
        .filter(|(_, n, _)| n.size().x > 0.0)
        .map(|(d, _, t)| (d.0, t.translation / s + offset))
        .collect();
    out.sort_by_key(|(i, _)| *i);
    if drawn.drawn != out {
        drawn.drawn = out;
    }
    let mut targets: Vec<(String, [f32; 4])> = taps
        .iter()
        .filter(|(_, n, _, v)| n.size().x > 0.0 && n.size().y > 0.0 && v.get())
        .map(|(t, n, g, _)| {
            let size = n.size() / s;
            let c = g.translation / s + offset;
            (
                t.0.clone(),
                [c.x - size.x / 2.0, c.y - size.y / 2.0, size.x, size.y],
            )
        })
        .collect();
    targets.sort_by(|a, b| a.0.cmp(&b.0));
    if drawn.targets != targets {
        drawn.targets = targets;
    }
    // The bones of the rider standing in the dressing room, as rendered.
    let size = Vec2::new(w.width(), w.height());
    let bones: Vec<Option<Vec2>> = match &scene.rider {
        Some(r) if view.tabs.is_some() && !r.key.on_stand => r
            .anchors
            .iter()
            .map(|a| {
                let e = r.nodes.get(a.node).copied()?;
                let g = globals.get(e).ok()?;
                view_to_window(&view, size, g.transform_point(a.local))
            })
            .collect(),
        _ => Vec::new(),
    };
    if drawn.bones != bones {
        drawn.bones = bones;
    }
}

/// The ride window at [`RIDE_WINDOW_FPS`]: the world camera renders only
/// some frames.
fn ride_window(
    time: Res<Time>,
    view: Res<WorkshopView>,
    mut scene: ResMut<Scene>,
    mut cams: Query<&mut Camera, With<FollowCamera>>,
    warm: Option<Res<crate::tiles_ahead::WarmAhead>>,
) {
    if !scene.open {
        return;
    }
    scene.since_frame += time.delta_secs();
    let due = scene.since_frame >= 1.0 / RIDE_WINDOW_FPS;
    if due {
        scene.since_frame = 0.0;
    }
    for mut c in &mut cams {
        let want = view.ride_window && due || warm.as_deref().is_some_and(|w| w.0);
        if c.is_active != want {
            c.is_active = want;
        }
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)] // a Bevy system
fn draw_ui(
    mut commands: Commands,
    view: Res<WorkshopView>,
    scene: Res<Scene>,
    cams: Query<(&Camera, &GlobalTransform)>,
    mut texts: ParamSet<(
        Query<&mut Text, With<StatusText>>,
        Query<&mut Text, With<HeartsText>>,
        Query<&mut Text, With<HintText>>,
        Query<&mut Text, With<CaptionSpan>>,
        Query<&mut Text, With<FocusLabelText>>,
    )>,
    mut nodes: ParamSet<(
        Query<(Entity, &mut Node), With<Panel>>,
        Query<(Entity, &mut Node), With<DialogBox>>,
        Query<&mut Node, With<RideWindow>>,
        Query<&mut Node, With<BackButton>>,
        Query<&mut Node, With<CaptionText>>,
        Query<(&mut Node, &mut BorderColor), With<ToWorkshopButton>>,
        Query<
            (&mut Node, &mut BorderColor, Has<GoRideButton>),
            (
                Or<(With<ToDressingButton>, With<GoRideButton>)>,
                Without<ToWorkshopButton>,
            ),
        >,
        Query<&mut Node, With<FocusLabel>>,
    )>,
    cards: Query<Entity, With<Cards>>,
    markers: Query<Entity, With<Markers>>,
    mut last: Local<Option<WorkshopView>>,
    mut last_ui: Local<Option<Entity>>,
    mut last_aspect: Local<f32>,
    mut list_from: Local<(String, usize)>,
    mut thumbs: ResMut<crate::thumbs::Thumbnails>,
    mut images: ResMut<Assets<Image>>,
    (windows, safe, ui_scale, mut drawn, strip): (
        Query<&Window, With<PrimaryWindow>>,
        Option<Res<crate::safe_area::SafeArea>>,
        Option<Res<UiScale>>,
        ResMut<WorkshopMarkersDrawn>,
        Option<Res<crate::workshop_strip::TileStripState>>,
    ),
) {
    if !view.open || scene.ui.is_none() {
        *last = None;
        return;
    }
    // A rebuilt scene (a bike bought, spec 4D): its new UI drawn whole.
    if *last_ui != scene.ui {
        *last_ui = scene.ui;
        *last = None;
    }
    let font = |vh: f32| TextFont {
        font_size: FontSize::VMin(vh),
        ..default()
    };
    if let Ok(mut t) = texts.p0().single_mut() {
        t.0.clone_from(&view.status);
    }
    if let Ok(mut t) = texts.p1().single_mut() {
        t.0.clone_from(&view.hearts);
    }
    if let Ok(mut t) = texts.p2().single_mut() {
        t.0.clone_from(&view.hint);
    }
    // On an upright window the note goes into the picker's panel, under
    // the tiles (the user's iPhone, 2026-12-19: the note lay over the
    // panel's tiles); elsewhere it stays at the bottom left.
    let upright_now = windows.single().is_ok_and(|w| w.width() < w.height());
    let caption_in_panel = upright_now && view.picker.is_some();
    if let Ok(mut n) = nodes.p4().single_mut() {
        n.display = if view.caption.is_some() && !caption_in_panel {
            Display::Flex
        } else {
            Display::None
        };
    }
    if let Ok(mut t) = texts.p3().single_mut() {
        t.0 = view.caption.clone().unwrap_or_default();
    }
    if let Ok(mut n) = nodes.p2().single_mut() {
        n.display = if view.ride_window && view.picker.is_none() {
            Display::Flex
        } else {
            Display::None
        };
    }
    if let Ok(mut n) = nodes.p3().single_mut() {
        n.display = if (view.touch || view.back_by_mouse) && view.own_back {
            Display::Flex
        } else {
            Display::None
        };
    }
    for (shown, which) in [
        (view.to_workshop, 5),
        (view.to_dressing, 6),
        (view.go_ride, 7),
    ] {
        let set = |mut n: Mut<Node>, mut b: Mut<BorderColor>| {
            let display = if shown.is_some() {
                Display::Flex
            } else {
                Display::None
            };
            if n.display != display {
                n.display = display;
            }
            let colour = BorderColor::all(if shown == Some(true) {
                FOCUS
            } else {
                Color::srgba(0.35, 0.85, 1.0, 0.9)
            });
            if *b != colour {
                *b = colour;
            }
        };
        if which == 5 {
            if let Ok((n, b)) = nodes.p5().single_mut() {
                set(n, b);
            }
        } else {
            // "Dressing room ›" (6) and the garage door's "Go Ride!" (7).
            for (n, b, ride) in nodes.p6().iter_mut() {
                if ride == (which == 7) {
                    set(n, b);
                }
            }
        }
    }
    // Cards and markers follow the camera: rebuilt every frame (a few
    // nodes), placed from this frame's camera (the view the app wrote just
    // before, [`WorkshopDrawSet`]) and in UI px – the window position less
    // the safe area's offset, over `UiScale` (a phone's 0.75 put them off
    // their parts, 2026-12-01).
    let cam = scene.camera.and_then(|c| cams.get(c).ok());
    let window = windows.single().ok();
    let size = window.map_or_else(
        || {
            cam.and_then(|(c, _)| c.logical_viewport_size())
                .unwrap_or(Vec2::new(1280.0, 720.0))
        },
        |w| Vec2::new(w.width(), w.height()),
    );
    let (offset, ui_size) = window.map_or((Vec2::ZERO, size), |w| {
        crate::safe_area::ui_area(w, safe.as_deref())
    });
    let k = ui_scale.map_or(1.0, |s| s.0).max(0.1);
    let on_window = |p: Vec3| view_to_window(&view, size, p);
    let project = |p: Vec3| on_window(p).map(|at| window_to_ui(at, offset, k));
    let layout = ocw_assets::workshop::layout(view.bikes.len());
    // The door's "Go Ride!" sign hangs on the roller-shutter door in the
    // 3D room (the user, 2026-12-07): placed from this frame's camera,
    // hidden while the door is out of the picture.
    for (mut n, _, ride) in nodes.p6().iter_mut() {
        if !ride {
            continue;
        }
        if view.go_ride.is_some() {
            let at = on_window(go_ride_sign(&layout)).unwrap_or_else(|| go_ride_dock(size));
            let at = window_to_ui(at, offset, k);
            n.left = px(at.x - 100.0);
            n.top = px(at.y - 28.0);
        } else {
            n.display = Display::None;
        }
    }
    let width = ui_size.x / k;
    // Name cards only in the room views (not at the stand or the picker).
    let rooms = view.picker.is_none() && view.hotspots.is_empty() && view.rider.is_none();
    if let Ok(cards) = cards.single() {
        commands.entity(cards).despawn_children();
        for (i, b) in view.bikes.iter().enumerate() {
            if !rooms || (i == view.stand && view.swap.is_none()) {
                continue;
            }
            let Some(h) = layout.hooks.get(i) else {
                continue;
            };
            let Some(at) = project(h.card) else { continue };
            let focused = view.focus == Some(i);
            let lines = if focused {
                b.card.clone()
            } else {
                b.card.iter().take(1).cloned().collect()
            };
            commands.entity(cards).with_children(|c| {
                c.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        left: px(at.x - 115.0),
                        top: px(at.y - 14.0 - 26.0 * (lines.len() as f32 - 1.0)),
                        width: px(230.0),
                        flex_direction: FlexDirection::Column,
                        align_items: AlignItems::Center,
                        padding: UiRect::all(px(4.0)),
                        border: UiRect::all(px(if focused { 3.0 } else { 1.0 })),
                        border_radius: BorderRadius::all(px(6.0)),
                        ..default()
                    },
                    BackgroundColor(Color::srgba(
                        0.95,
                        0.93,
                        0.88,
                        if focused { 0.95 } else { 0.8 },
                    )),
                    BorderColor::all(if focused {
                        Color::srgb(1.0, 0.78, 0.24)
                    } else {
                        Color::srgba(0.0, 0.0, 0.0, 0.3)
                    }),
                ))
                .with_children(|card| {
                    for (k, l) in lines.iter().enumerate() {
                        // The bike's name in the headings' font.
                        card.spawn((
                            Text::new(l.clone()),
                            if k == 0 {
                                crate::font::heading(FontSize::VMin(2.2))
                            } else {
                                font(1.7)
                            },
                            TextColor(Color::srgb(0.1, 0.1, 0.12)),
                        ));
                    }
                });
            });
        }
        // The condition card (W6): bottom left, while no picker is open.
        if !view.condition.is_empty() && view.picker.is_none() {
            commands.entity(cards).with_children(|c| {
                c.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        left: vw(2.5),
                        bottom: vh(16.0),
                        max_width: vw(42.0),
                        flex_direction: FlexDirection::Column,
                        row_gap: vh(0.4),
                        padding: UiRect::axes(vh(1.6), vh(1.1)),
                        border: UiRect::all(px(2.0)),
                        border_radius: BorderRadius::all(vh(1.0)),
                        ..default()
                    },
                    BackgroundColor(Color::srgba(0.02, 0.03, 0.05, 0.82)),
                    BorderColor::all(Color::srgba(0.98, 0.52, 0.12, 0.9)),
                ))
                .with_children(|card| {
                    for (k, l) in view.condition.iter().enumerate() {
                        card.spawn((
                            Text::new(l.clone()),
                            font(if k == 0 { 2.6 } else { 2.1 }),
                            TextColor(if k == 0 {
                                Color::srgb(1.0, 0.78, 0.24)
                            } else {
                                Color::WHITE
                            }),
                        ));
                    }
                });
            });
        }
        // The "+" hook.
        if let Some(h) = layout.hooks.last()
            && rooms
            && let Some(at) = project(h.card)
        {
            commands.entity(cards).with_children(|c| {
                c.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        left: px(at.x - 40.0),
                        top: px(at.y - 14.0),
                        width: px(80.0),
                        justify_content: JustifyContent::Center,
                        border: UiRect::all(px(if view.plus_focused { 3.0 } else { 1.0 })),
                        border_radius: BorderRadius::all(px(6.0)),
                        ..default()
                    },
                    BackgroundColor(Color::srgba(0.95, 0.93, 0.88, 0.7)),
                    BorderColor::all(if view.plus_focused {
                        Color::srgb(1.0, 0.78, 0.24)
                    } else {
                        Color::srgba(0.0, 0.0, 0.0, 0.3)
                    }),
                    children![(
                        Text::new("+"),
                        font(2.6),
                        TextColor(Color::srgb(0.1, 0.1, 0.12))
                    )],
                ));
            });
        }
    }
    drawn.projected = view.hotspots.iter().map(|h| on_window(h.pos)).collect();
    // The markers apart where they would overlap (4B *Markers apart*),
    // each joined to its part by a thin line.
    let spread = spread_markers(&drawn.projected);
    drawn.focus = view
        .station_focus
        .as_ref()
        .and_then(|(p, n)| on_window(*p).map(|a| (n.clone(), a)));
    // The focused marker's label: where and what (None: hidden).
    let mut label: Option<(Val, Val, f32, f32, String)> = None;
    if let Ok(markers) = markers.single() {
        commands.entity(markers).despawn_children();
        for (i, h) in view.hotspots.iter().enumerate() {
            let (Some(anchor), Some(dot)) = (drawn.projected[i], spread[i]) else {
                continue;
            };
            let at = window_to_ui(dot, offset, k);
            let part = window_to_ui(anchor, offset, k);
            let r = if h.focused { 13.0 } else { 9.0 };
            commands.entity(markers).with_children(|m| {
                if dot.distance(anchor) > MARKER_LEADER_FROM {
                    // The line from the part to the dot's edge and a small
                    // point on the part: what the button changes.
                    let d = at - part;
                    let len = (d.length() - r).max(0.0);
                    let mid = part + d.normalize_or_zero() * len * 0.5;
                    m.spawn((
                        Node {
                            position_type: PositionType::Absolute,
                            left: px(mid.x - len * 0.5),
                            top: px(mid.y - 1.0),
                            width: px(len),
                            height: px(2.0),
                            ..default()
                        },
                        UiTransform::from_rotation(Rot2::radians(d.y.atan2(d.x))),
                        BackgroundColor(Color::srgba(1.0, 1.0, 1.0, 0.85)),
                    ));
                    m.spawn((
                        Node {
                            position_type: PositionType::Absolute,
                            left: px(part.x - 3.0),
                            top: px(part.y - 3.0),
                            width: px(6.0),
                            height: px(6.0),
                            border_radius: BorderRadius::all(px(3.0)),
                            ..default()
                        },
                        BackgroundColor(Color::WHITE),
                    ));
                }
                m.spawn((
                    MarkerDot(i),
                    Node {
                        position_type: PositionType::Absolute,
                        left: px(at.x - r),
                        top: px(at.y - r),
                        width: px(2.0 * r),
                        height: px(2.0 * r),
                        border: UiRect::all(px(2.0)),
                        border_radius: BorderRadius::all(px(r)),
                        ..default()
                    },
                    BackgroundColor(match (h.focused, h.damage) {
                        (true, _) => Color::srgba(1.0, 0.78, 0.24, 0.95),
                        // A damaged part: its status colour (W6).
                        (false, Some(s)) => crate::damage_hud::status_color(s).with_alpha(0.9),
                        (false, None) => Color::srgba(0.35, 0.85, 1.0, 0.75),
                    }),
                    BorderColor::all(Color::WHITE),
                ));
                if h.focused {
                    // Left of the marker on the right of the window.
                    let right_side = at.x > width * 0.6;
                    label = Some((
                        if right_side {
                            Val::Auto
                        } else {
                            px(at.x + 20.0)
                        },
                        if right_side {
                            px(width - at.x + 20.0)
                        } else {
                            Val::Auto
                        },
                        0.45 * width,
                        at.y - 16.0,
                        h.label.clone(),
                    ));
                }
            });
        }
    }
    if let Ok(mut n) = nodes.p7().single_mut() {
        let display = if label.is_some() {
            Display::Flex
        } else {
            Display::None
        };
        if n.display != display {
            n.display = display;
        }
        if let Some((left, right, max_w, top, _)) = &label {
            let (left, right, max_w, top) = (*left, *right, px(*max_w), px(*top));
            if n.left != left || n.right != right || n.max_width != max_w || n.top != top {
                n.left = left;
                n.right = right;
                n.max_width = max_w;
                n.top = top;
            }
        }
    }
    if let Some((_, _, _, _, text)) = &label
        && let Ok(mut t) = texts.p4().single_mut()
        && t.0 != *text
    {
        t.0 = text.clone();
    }
    // The room's focus (keys, pad, mouse) and the station's name on
    // arrival.
    if let Ok(markers) = markers.single() {
        if let Some((pos, name)) = &view.station_focus
            && let Some(at) = project(*pos)
        {
            let r = 22.0;
            commands.entity(markers).with_children(|m| {
                m.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        left: px(at.x - r),
                        top: px(at.y - r),
                        width: px(2.0 * r),
                        height: px(2.0 * r),
                        border: UiRect::all(px(4.0)),
                        border_radius: BorderRadius::all(px(r)),
                        ..default()
                    },
                    BorderColor::all(FOCUS),
                    BackgroundColor(Color::srgba(1.0, 0.78, 0.24, 0.15)),
                ));
                m.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        left: px(at.x + r + 6.0),
                        top: px(at.y - 14.0),
                        padding: UiRect::axes(px(8.0), px(3.0)),
                        border_radius: BorderRadius::all(px(6.0)),
                        ..default()
                    },
                    BackgroundColor(Color::srgba(0.02, 0.03, 0.05, 0.8)),
                    children![(Text::new(name.clone()), font(2.4), TextColor(FOCUS))],
                ));
            });
        }
        if let Some((name, alpha)) = &view.arrival {
            commands.entity(markers).with_children(|m| {
                m.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        top: vh(18.0),
                        width: percent(100),
                        justify_content: JustifyContent::Center,
                        ..default()
                    },
                    children![(
                        Text::new(name.clone()),
                        font(5.0),
                        TextColor(Color::srgba(1.0, 1.0, 1.0, *alpha)),
                        TextShadow::default(),
                    )],
                ));
            });
        }
    }
    // The picker and the dialog: rebuilt when they change (or the window's
    // shape: the card is fitted to the panel).
    let aspect = cam
        .and_then(|(c, _)| c.logical_viewport_size())
        .map_or(16.0 / 9.0, |s| s.x / s.y.max(1.0));
    let resized = (aspect - *last_aspect).abs() > 0.01;
    *last_aspect = aspect;
    // A phone held upright (4C *Dressing room*, v7.96): the picker below
    // the rider across the width, no tabs (the markers open the items) – not a narrow
    // column at the side.
    if resized {
        let upright = aspect < 1.0;
        if let Ok((_, mut n)) = nodes.p0().single_mut() {
            (n.top, n.bottom, n.left, n.right, n.width) = if upright {
                (
                    vh(PORTRAIT_PANEL_TOP * 100.0),
                    vh(6.5),
                    vw(2.0),
                    vw(2.0),
                    Val::Auto,
                )
            } else {
                (vh(8.5), vh(8.0), Val::Auto, vw(1.5), vw(40.0))
            };
        }
    }
    let caption_changed = aspect < 1.0
        && view.picker.is_some()
        && last.as_ref().is_some_and(|l| l.caption != view.caption);
    let changed =
        resized || caption_changed || last.as_ref().is_none_or(|l| l.picker != view.picker);
    if changed {
        if let Ok((panel, mut n)) = nodes.p0().single_mut() {
            n.display = if view.picker.is_some() {
                Display::Flex
            } else {
                Display::None
            };
            commands.entity(panel).despawn_children();
            if let Some(p) = &view.picker {
                let note = view.caption.as_deref().filter(|_| aspect < 1.0);
                let offset = strip
                    .as_deref()
                    .map_or(0.0, |s| s.spawn_offset(&p.title, p.rows.len()));
                // The list stays where it was, as far as the focus allows.
                if list_from.0 != p.title {
                    *list_from = (p.title.clone(), 0);
                }
                let list = list_room(p, ui_size / k, list_from.1);
                if !p.keypad {
                    list_from.1 = list.rows.start;
                }
                spawn_picker(
                    &mut commands,
                    panel,
                    PickerLook {
                        p,
                        size: ui_size / k,
                        list,
                        aspect,
                        note,
                        strip_offset: offset,
                    },
                    &mut thumbs,
                    &mut images,
                );
            }
        }
        if let Ok((dialog, mut n)) = nodes.p1().single_mut() {
            let d = view.picker.as_ref().and_then(|p| p.dialog.as_ref());
            n.display = if d.is_some() {
                Display::Flex
            } else {
                Display::None
            };
            commands.entity(dialog).despawn_children();
            if let Some(d) = d {
                spawn_dialog(&mut commands, dialog, d);
            }
        }
    }
    *last = Some(view.clone());
}

/// Where the picker starts on an upright window (a share of its height;
/// the model leaves taps there to the panel).
pub const PORTRAIT_PANEL_TOP: f32 = 0.52;

/// The mirror's render layer: the mirror's picture is seen by the
/// workshop camera only, never by the mirror camera itself.
pub const MIRROR_LAYER: usize = 8;

/// The mirror camera of a workshop camera at `eye` (spec 4C: a planar
/// reflection): the eye mirrored at the glass plane (x = glass.x, facing
/// −X), looking straight at the glass (so its picture plane is the
/// glass's), its near plane on the glass (nothing behind the mirror), and
/// a sub view of a frustum centred on the eye's foot point that is
/// exactly the glass rectangle. The picture maps onto the glass with
/// [`mirror_uv`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MirrorCam {
    pub eye: Vec3,
    /// Vertical field of view of the full frustum (rad).
    pub fov: f32,
    pub near: f32,
    pub sub: bevy::camera::SubCameraView,
}

/// Millimetres per unit of the sub view (its sizes are integers).
const MIRROR_GRID: f32 = 1000.0;

pub fn mirror_cam(eye: Vec3, glass: Vec3, half: Vec2) -> Option<MirrorCam> {
    let d = glass.x - eye.x;
    if d < 0.05 {
        // At or behind the glass: nothing to see.
        return None;
    }
    let mirrored = Vec3::new(glass.x + d, eye.y, eye.z);
    let (zmin, zmax) = (glass.z - half.x, glass.z + half.x);
    let (ymin, ymax) = (glass.y - half.y, glass.y + half.y);
    let hw = (eye.z - zmin).abs().max((zmax - eye.z).abs()) + 0.01;
    let hh = (eye.y - ymin).abs().max((ymax - eye.y).abs()) + 0.01;
    // The camera's right is −Z (it looks along −X), screen y down.
    let full = UVec2::new(
        (2.0 * hw * MIRROR_GRID).ceil() as u32,
        (2.0 * hh * MIRROR_GRID).ceil() as u32,
    );
    let hw = full.x as f32 / (2.0 * MIRROR_GRID);
    let hh = full.y as f32 / (2.0 * MIRROR_GRID);
    Some(MirrorCam {
        eye: mirrored,
        fov: 2.0 * (hh / d).atan(),
        near: d + 0.005,
        sub: bevy::camera::SubCameraView {
            full_size: full,
            offset: Vec2::new(
                (eye.z - zmax + hw) * MIRROR_GRID,
                (eye.y + hh - ymax) * MIRROR_GRID,
            ),
            size: UVec2::new(
                (2.0 * half.x * MIRROR_GRID).round() as u32,
                (2.0 * half.y * MIRROR_GRID).round() as u32,
            ),
        },
    })
}

/// Texture coordinates of the glass point `p` (x ignored) in the mirror
/// camera's picture: left of the picture = the glass's +Z edge (the
/// camera looks back into the room), top = the top edge.
pub fn mirror_uv(glass: Vec3, half: Vec2, p: Vec3) -> Vec2 {
    Vec2::new(
        (glass.z + half.x - p.z) / (2.0 * half.x),
        (glass.y + half.y - p.y) / (2.0 * half.y),
    )
}

/// The glass's picture: a quad just in front of the glass, facing −X,
/// with the [`mirror_uv`] mapping.
fn mirror_mesh(glass: Vec3, half: Vec2) -> Mesh {
    let x = glass.x - 0.002;
    let corners = [
        Vec3::new(x, glass.y - half.y, glass.z - half.x),
        Vec3::new(x, glass.y - half.y, glass.z + half.x),
        Vec3::new(x, glass.y + half.y, glass.z + half.x),
        Vec3::new(x, glass.y + half.y, glass.z - half.x),
    ];
    let mut m = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    m.insert_attribute(
        Mesh::ATTRIBUTE_POSITION,
        corners.iter().map(|c| c.to_array()).collect::<Vec<_>>(),
    );
    m.insert_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[-1.0f32, 0.0, 0.0]; 4]);
    m.insert_attribute(
        Mesh::ATTRIBUTE_UV_0,
        corners
            .iter()
            .map(|c| mirror_uv(glass, half, *c).to_array())
            .collect::<Vec<_>>(),
    );
    m.insert_indices(Indices::U32(vec![0, 2, 1, 0, 3, 2]));
    m
}

/// The rider in the changing corner (spec 4C, W4).
#[derive(Debug, Clone, PartialEq)]
pub struct RiderShow {
    /// The look with the character (the picker's preview applied).
    pub look: ocw_core::RiderLook,
    /// The rider variants of the worn kit (`ocw_assets::rider::VARIANTS`).
    pub kit: Vec<String>,
    /// The rider's name (the newk.it kit prints it, spec 14 Phase 8, 8E).
    pub name: String,
    /// *Try on the bike*: on the stand bike, pedalling slowly.
    pub on_stand: bool,
    /// Turned about the vertical (rad).
    pub yaw: f32,
    /// The self-tinting lens goes from clear to dark and back (its page in
    /// the dressing room, 4C); else it is as light as indoors.
    pub lens_cycle: bool,
}

/// The self-tinting lens in the workshop: nearly clear, as indoors.
pub const ROOM_TINT: f32 = 0.12;

/// Its way from clear to dark and back on its page in the dressing room,
/// quicker than outside (s).
pub const TINT_CYCLE_S: f32 = 7.0;

/// The self-tinting lens `t` s into its show: clear and dark for a moment
/// each, the change between them.
pub fn cycled_tint(t: f32) -> f32 {
    let x = 0.5 - 0.7 * (t / TINT_CYCLE_S * std::f32::consts::TAU).cos();
    x.clamp(0.0, 1.0)
}

/// Cadence of *Try on the bike* (rpm): slow pedalling.
pub const TRY_ON_RPM: f64 = 45.0;

/// The rider model's root scale for a character (the body height; as
/// `ocw_assets::pose::BodyFit` clamps it).
pub fn body_scale(c: &ocw_core::Character) -> f32 {
    let s = c.validated().scale();
    let s = if s.is_finite() {
        s.clamp(0.7, 1.3)
    } else {
        1.0
    };
    if (s - 1.0).abs() < 1e-4 { 1.0 } else { s }
}

/// The standing rider's root at the mirror (spec 4C): the feet on the
/// floor in front of the glass, turned by `yaw` about the vertical.
pub fn standing_rider_root(layout: &Layout, scale: f32, yaw: f32) -> Transform {
    let (feet, rot) = layout.mirror_rider();
    let rig = ocw_assets::shipped::rider_rig();
    let sole = rig.leg() - rig.cleat.y;
    Transform::from_translation(feet + Vec3::Y * sole * scale)
        .with_rotation(rot * Quat::from_rotation_y(yaw))
}

/// The idle pose of the standing rider at time `t` (s): as
/// [`sync_rider`] poses it.
fn standing_pose(c: &ocw_core::Character, t: f32) -> ocw_assets::pose::Pose {
    ocw_assets::pose::idle_aged(
        &ocw_assets::shipped::rider_rig(),
        t,
        c.validated().age.idle_hunch(),
    )
}

/// Every node of the standing rider in the workshop's world (yaw, idle
/// pose at `t`): the same transforms [`spawn_rider_model`] and
/// [`sync_rider`] give the node entities, composed as Bevy's transform
/// propagation composes them.
pub fn standing_rider_nodes(
    layout: &Layout,
    c: &ocw_core::Character,
    yaw: f32,
    t: f32,
) -> Vec<Mat4> {
    let model = ocw_assets::shipped::rider_model();
    let c = c.validated();
    let scale = body_scale(&c);
    let pose = standing_pose(&c, t);
    let posed: HashMap<&str, Quat> = pose.rotations().into_iter().collect();
    let root = standing_rider_root(layout, scale, yaw).to_matrix();
    let mut out: Vec<Mat4> = Vec::with_capacity(model.nodes.len());
    for (i, node) in model.nodes.iter().enumerate() {
        let mut translation = ocw_assets::rider::node_translation(model, i, &c);
        let mut rotation = node.rotation;
        if node.name == ocw_assets::pose::nodes::PELVIS {
            (translation, rotation) = pose.pelvis;
        } else if let Some(q) = posed.get(node.name.as_str()) {
            rotation = *q;
        }
        let local = Transform {
            translation,
            rotation,
            scale: if node.parent.is_none() {
                Vec3::splat(scale)
            } else {
                node.scale
            },
        }
        .to_matrix();
        let parent = node
            .parent
            .and_then(|p| out.get(p).copied())
            .unwrap_or(root);
        out.push(parent * local);
    }
    out
}

/// A body marker's anchor (spec 4C *Markers on their parts*): a node of
/// the rider model (its bone) and the point in its frame. The markers
/// follow the skeleton – the rider turned, the idle animation – instead
/// of standing where the body was at rest (the user's iPhone,
/// 2026-12-02: "when the torso is rotated, the blue dots stay in their
/// place, but they have to rotate with the torso").
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BodyAnchor {
    pub node: usize,
    pub local: Vec3,
}

/// The number of the rider's buttons (`ocw_assets::workshop::RIDER_SPOTS`).
pub const BODY_MARKERS: usize = ocw_assets::workshop::RIDER_SPOTS.len();

/// The bones of the body markers in `RIDER_SPOTS` order (helmet, cap,
/// hair, glasses, face, moustache, beard on the head; jersey, body,
/// gloves, shorts, socks, shoes): a list of candidates – the nearest to
/// the marker at rest is taken (the left or the right hand, shin, foot).
const ANCHOR_BONES: [&[&str]; BODY_MARKERS] = {
    use ocw_assets::pose::nodes::*;
    [
        &[HEAD],
        &[HEAD],
        &[HEAD],
        &[HEAD],
        &[HEAD],
        &[HEAD],
        &[HEAD],
        &[TORSO],
        &[PELVIS, TORSO],
        &[HAND[0], HAND[1], FOREARM[0], FOREARM[1]],
        &[SHIN[0], SHIN[1], THIGH[0], THIGH[1]],
        &[SHIN[0], SHIN[1]],
        &[FOOT[0], FOOT[1]],
    ]
};

/// The body markers' anchors for character `c`: each marker of the
/// layout's rest positions (`Layout::rider_hotspots`, the rider unturned
/// at the start of the idle animation) tied to its bone.
pub fn body_anchors(layout: &Layout, c: &ocw_core::Character) -> [BodyAnchor; BODY_MARKERS] {
    let model = ocw_assets::shipped::rider_model();
    let rest = standing_rider_nodes(layout, c, 0.0, 0.0);
    let spots = layout.rider_hotspots(c.validated().scale());
    std::array::from_fn(|i| {
        let spot = spots[i];
        let best = ANCHOR_BONES[i]
            .iter()
            .filter_map(|n| model.node(n))
            .filter(|n| *n < rest.len())
            .min_by(|a, b| {
                let da = rest[*a].transform_point3(Vec3::ZERO).distance(spot);
                let db = rest[*b].transform_point3(Vec3::ZERO).distance(spot);
                da.total_cmp(&db)
            });
        match best {
            Some(node) => BodyAnchor {
                node,
                local: rest[node].inverse().transform_point3(spot),
            },
            // (A model without the bone: the marker stays at rest.)
            None => BodyAnchor {
                node: usize::MAX,
                local: spot,
            },
        }
    })
}

/// An anchor's world point for the nodes' world transforms `nodes`.
pub fn anchor_point(a: &BodyAnchor, nodes: &[Mat4]) -> Vec3 {
    nodes
        .get(a.node)
        .map_or(a.local, |m| m.transform_point3(a.local))
}

/// The body markers' world points of the standing rider turned by `yaw`
/// at time `t` of the idle animation – where its bones are this frame.
pub fn standing_rider_spots(
    layout: &Layout,
    c: &ocw_core::Character,
    yaw: f32,
    t: f32,
) -> [Vec3; BODY_MARKERS] {
    let anchors = body_anchors(layout, c);
    let nodes = standing_rider_nodes(layout, c, yaw, t);
    anchors.map(|a| anchor_point(&a, &nodes))
}

/// The spawned rider of the changing corner.
struct ShownRider {
    key: RiderShow,
    root: Entity,
    /// The rider model's node entities (PLACEHOLDER for hidden ones).
    nodes: Vec<Entity>,
    body: ocw_assets::pose::BodyFit,
    /// The body markers' bones (for [`WorkshopMarkersDrawn::bones`]).
    anchors: [BodyAnchor; BODY_MARKERS],
    crank: f32,
    /// The entity it hangs under (the room, or the stand bike).
    parent: Option<Entity>,
}

/// Spawns the rider model with `look` and the worn `kit` on `layer`: its
/// root (scaled to the body height, `scale`) and the node entities
/// (`Entity::PLACEHOLDER` for the hidden ones). With `pose`, the nodes
/// take that standing pose at once (the thumbnails, which are never
/// animated); else the caller poses them. Shared by the changing corner
/// and the character thumbnails (spec §14 Phase 4, 4N).
#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_rider_model(
    commands: &mut Commands,
    look: &ocw_core::RiderLook,
    name: &str,
    kit: &[String],
    layer: RenderLayers,
    scale: f32,
    pose: Option<&ocw_assets::pose::Pose>,
    tint: gear::LensTint,
    meshes: &mut Assets<Mesh>,
    mesh_cache: &mut HashMap<usize, NodeMeshes>,
    materials: &mut Assets<GearMaterial>,
    mat_cache: &mut HashMap<Vec<u32>, Handle<GearMaterial>>,
) -> (Entity, Vec<Entity>) {
    let rider_model = ocw_assets::shipped::rider_model();
    let c = look.character.validated();
    let mut colours = crate::riders::avatar_colours(ocw_core::RiderId(0), true, Some(look));
    colours.kit.name = crate::riders::kit_name(Some(look), name);
    colours.gloved_tips = ocw_assets::rider::hand::covers_fingertips(kit);
    // Indoors (4C): the lenses mirror the room.
    colours.open_sky = 0.0;
    colours.self_tint = crate::lens::worn(kit).then_some(tint);
    let hands_shown = pose.map_or([ocw_assets::rider::hand::HandShape::Relaxed; 2], |p| {
        p.hand_shapes
    });
    let hidden: Vec<usize> = crate::riders::hidden_rider_nodes(Some(look), kit)
        .into_iter()
        .filter_map(|n| rider_model.node(n))
        .collect();
    // The figure's meshes (4S F2: base body and the kit's cut; the same
    // nodes as the shipped model's).
    let shaped = ocw_assets::shipped::rider_model_of(look);
    let ptr = shaped as *const Model as usize;
    let mut handles = mesh_cache
        .entry(ptr)
        .or_insert_with(|| upload(shaped, meshes, true))
        .clone();
    // The face at its place of the female-to-male slider (4S F3): its
    // nodes baked once per shape and step (kept under a key no model's
    // address takes).
    if c.face_slider != ocw_core::character::FACE_SLIDER_MALE {
        let key = usize::MAX - (usize::from(c.face) << 8 | usize::from(c.face_slider));
        let baked = mesh_cache.entry(key).or_insert_with(|| {
            let mut all: NodeMeshes = vec![Vec::new(); rider_model.nodes.len()];
            for (i, m) in crate::riders::bake_face(rider_model, c.face, c.face_slider, meshes) {
                all[i] = m;
            }
            all
        });
        for (i, m) in baked.iter().enumerate() {
            if !m.is_empty() {
                handles[i] = m.clone();
            }
        }
    }
    let root = commands
        .spawn((Transform::default(), Visibility::default(), layer.clone()))
        .id();
    let posed: HashMap<&str, Quat> = pose
        .map(|p| p.rotations().into_iter().collect())
        .unwrap_or_default();
    let mut nodes: Vec<Entity> = vec![Entity::PLACEHOLDER; rider_model.nodes.len()];
    for (i, node) in rider_model.nodes.iter().enumerate() {
        if hidden.iter().any(|h| rider_model.is_below(i, *h)) {
            continue;
        }
        let parent = node.parent.map_or(root, |p| nodes[p]);
        let mut translation = ocw_assets::rider::node_translation(rider_model, i, &c);
        let mut rotation = node.rotation;
        if let Some(p) = pose {
            if node.name == ocw_assets::pose::nodes::PELVIS {
                (translation, rotation) = p.pelvis;
            } else if let Some(q) = posed.get(node.name.as_str()) {
                rotation = *q;
            }
        }
        let e = commands
            .spawn((
                Transform {
                    translation,
                    rotation,
                    scale: if node.parent.is_none() {
                        Vec3::splat(scale)
                    } else {
                        node.scale
                    },
                },
                match ocw_assets::rider::hand::of_node(&node.name) {
                    Some((shape, side)) if hands_shown[side] != shape => Visibility::Hidden,
                    _ => Visibility::Inherited,
                },
                ChildOf(parent),
                layer.clone(),
            ))
            .id();
        let (girth, shift) = ocw_assets::rider::girth_transform(rider_model, i, &c);
        for (mesh, mat) in &handles[i] {
            let m = &rider_model.materials[*mat];
            let material =
                part_material(mat_cache, materials, &m.name, &node.name, m.color, &colours);
            let mut part = commands.spawn((
                Mesh3d(mesh.clone()),
                MeshMaterial3d(material),
                Transform::from_translation(shift).with_scale(girth),
                ChildOf(e),
                layer.clone(),
            ));
            if colours.self_tint.is_some() && gear::is_lens(&m.name, &node.name) {
                part.insert(crate::lens::GlassesLens {
                    avatar: root,
                    slot: m.name.clone(),
                    node: node.name.clone(),
                    model_color: m.color,
                });
            }
        }
        nodes[i] = e;
    }
    commands
        .entity(root)
        .insert(crate::lens::LensColours(colours));
    (root, nodes)
}

/// The self-tinting lens of the rider at the mirror ([`cycled_tint`]).
#[allow(clippy::too_many_arguments)] // a Bevy system: one parameter per resource
fn cycle_lens(
    view: Res<WorkshopView>,
    time: Res<Time>,
    scene: Res<Scene>,
    riders: Query<&crate::lens::LensColours>,
    mut lenses: Query<(&crate::lens::GlassesLens, &mut MeshMaterial3d<GearMaterial>)>,
    mut assets: ResMut<Assets<GearMaterial>>,
    mut materials: Local<crate::lens::LensMaterials>,
    mut since: Local<Option<f32>>,
) {
    let cycle = view.open && view.rider.as_ref().is_some_and(|r| r.lens_cycle);
    if !cycle && since.is_none() {
        return;
    }
    let level = if cycle {
        let t = since.map_or(0.0, |t| t + time.delta_secs());
        *since = Some(t);
        cycled_tint(t)
    } else {
        *since = None;
        ROOM_TINT
    };
    let Some(root) = scene.rider.as_ref().map(|r| r.root) else {
        return;
    };
    let Ok(colours) = riders.get(root) else {
        return;
    };
    let mut c = colours.0;
    c.self_tint = Some(gear::LensTint::Level(level));
    for (lens, mut m) in lenses.iter_mut().filter(|(l, _)| l.avatar == root) {
        let h = materials.get(&mut assets, lens, &c);
        if m.0 != h {
            m.0 = h;
        }
    }
}

#[allow(clippy::too_many_arguments)] // a Bevy system: one parameter per resource
fn sync_rider(
    mut commands: Commands,
    time: Res<Time>,
    view: Res<WorkshopView>,
    models: Res<BikeModels>,
    mut scene: ResMut<Scene>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<GearMaterial>>,
    mut transforms: Query<&mut Transform>,
    mut visibility: Query<&mut Visibility>,
    blinks: Option<Res<crate::riders::BlinkControl>>,
) {
    if !view.open || scene.root.is_none() {
        return;
    }
    // A respawned stand bike took the rider on it with it.
    let stand_now = scene
        .bikes
        .get(view.stand)
        .and_then(|b| b.as_ref())
        .map(|b| b.2);
    if scene
        .rider
        .as_ref()
        .is_some_and(|r| r.key.on_stand && r.parent.is_some() && r.parent != stand_now)
    {
        scene.rider = None;
    }
    let Some(show) = view.rider.clone() else {
        if let Some(r) = scene.rider.take() {
            commands.entity(r.root).try_despawn();
            // The stand bike back without the rider's saddle and cranks.
            if r.key.on_stand
                && let Some(b) = scene.bikes.get_mut(view.stand)
                && let Some((_, _, e, _)) = b.take()
            {
                commands.entity(e).despawn();
            }
        }
        return;
    };
    let layout = ocw_assets::workshop::layout(view.bikes.len());
    let stand_bike = view
        .bikes
        .get(view.stand)
        .map(|b| models.get(b.profile, &b.variants));
    let fresh = scene.rider.as_ref().is_none_or(|r| {
        r.key.look != show.look || r.key.kit != show.kit || r.key.on_stand != show.on_stand
    });
    if fresh {
        let was_on_stand = scene.rider.as_ref().is_some_and(|r| r.key.on_stand);
        if let Some(r) = scene.rider.take() {
            commands.entity(r.root).try_despawn();
        }
        if was_on_stand != show.on_stand
            && let Some(b) = scene.bikes.get_mut(view.stand)
            && let Some((_, _, e, _)) = b.take()
        {
            // Respawned by `sync_bikes`: the saddle and cranks as built.
            commands.entity(e).despawn();
        }
        let rig = ocw_assets::shipped::rider_rig();
        let c = show.look.character.validated();
        let bike_rig = stand_bike
            .as_ref()
            .and_then(|b| ocw_assets::pose::BikeRig::from_model(&b.model).ok())
            .unwrap_or_else(|| ocw_assets::shipped::bike_rig(ProfileId::Road));
        let body = ocw_assets::pose::BodyFit::new(&rig.for_body(&c), &bike_rig, c.scale());
        let Scene {
            meshes: mesh_cache,
            materials: mat_cache,
            ..
        } = &mut *scene;
        let (root, nodes) = spawn_rider_model(
            &mut commands,
            &show.look,
            &show.name,
            &show.kit,
            layer(),
            body.scale,
            None,
            gear::LensTint::Level(ROOM_TINT),
            &mut meshes,
            mesh_cache,
            &mut materials,
            mat_cache,
        );
        scene.rider = Some(ShownRider {
            key: show.clone(),
            root,
            nodes,
            body,
            anchors: body_anchors(&layout, &show.look.character),
            crank: 0.0,
            parent: None,
        });
    }
    let root_entity = scene.root.expect("open");
    let stand = scene
        .bikes
        .get(view.stand)
        .and_then(|b| b.as_ref())
        .map(|(_, _, e, nodes)| (*e, nodes.clone()));
    let Some(r) = scene.rider.as_mut() else {
        return;
    };
    r.key.yaw = show.yaw;
    if !show.on_stand {
        // Standing in front of the mirror, the feet on the floor (the
        // body markers follow the same root and pose:
        // [`standing_rider_spots`]).
        if r.parent != Some(root_entity) {
            commands.entity(r.root).insert(ChildOf(root_entity));
            r.parent = Some(root_entity);
        }
        if let Ok(mut t) = transforms.get_mut(r.root) {
            *t = standing_rider_root(&layout, r.body.scale, show.yaw);
        }
        // Standing at ease (spec 4C): the idle animation, not the rest
        // pose; in the rider's own (unscaled) frame.
        let p = standing_pose(&r.key.look.character, time.elapsed_secs());
        let rider_model = ocw_assets::shipped::rider_model();
        let node = |name: &str| {
            rider_model
                .node(name)
                .map(|i| r.nodes[i])
                .filter(|e| *e != Entity::PLACEHOLDER)
        };
        if let Some(e) = node(ocw_assets::pose::nodes::PELVIS)
            && let Ok(mut t) = transforms.get_mut(e)
        {
            t.translation = p.pelvis.0;
            t.rotation = p.pelvis.1;
        }
        for (name, q) in p.rotations() {
            if let Some(e) = node(name)
                && let Ok(mut t) = transforms.get_mut(e)
            {
                t.rotation = q;
            }
        }
        // The idle pose's relaxed hands (bug 2026-11-17: after *Try on the
        // bike* the grip shapes stayed on the standing rider).
        let hands: Vec<_> = ocw_assets::rider::hand::HandShape::ALL
            .into_iter()
            .flat_map(|s| [(s, 0), (s, 1)])
            .filter_map(|(s, side)| Some((s, side, node(ocw_assets::rider::hand::node(s, side))?)))
            .collect();
        crate::riders::show_hands(&hands, p.hand_shapes, &mut visibility);
        // The rider in the mirror blinks (spec 14 Phase 4 Q33 (b)): near
        // the camera, as the riding rider does.
        let closed = blinks.map_or_else(Default::default, |b| b.0).closed(
            ocw_assets::blink::seed(0),
            time.elapsed_secs_f64(),
            0.0,
        );
        let face = ocw_assets::rider::face_nodes(r.key.look.character.validated().face);
        for lid in face.lids {
            if let Some(e) = node(lid)
                && let Ok(mut t) = transforms.get_mut(e)
            {
                t.rotation = ocw_assets::rider::blink_lid_rotation(closed);
            }
        }
        return;
    }
    // On the stand bike: in its frame, pedalling slowly (spec 4C).
    let Some((bike_e, bike_nodes)) = stand else {
        return;
    };
    let Some(built) = stand_bike else { return };
    if r.parent != Some(bike_e) {
        commands.entity(r.root).insert(ChildOf(bike_e));
        r.parent = Some(bike_e);
    }
    r.crank = ocw_assets::anim::advance_crank(r.crank, TRY_ON_RPM, time.delta_secs());
    let params = ocw_assets::pose::PoseParams {
        crank: r.crank,
        ..Default::default()
    };
    let p = ocw_assets::pose::pose(&r.body.rider, &r.body.bike, &r.body.fit, &params);
    let rider_model = ocw_assets::shipped::rider_model();
    let find = |name: &str| -> Option<Entity> {
        if let Some(i) = rider_model.node(name) {
            return (r.nodes[i] != Entity::PLACEHOLDER).then_some(r.nodes[i]);
        }
        built
            .model
            .node(name)
            .and_then(|i| bike_nodes.get(i).copied())
    };
    if let Ok(mut t) = transforms.get_mut(r.root) {
        *t = Transform::IDENTITY;
    }
    if let Some(e) = find(ocw_assets::pose::nodes::PELVIS)
        && let Ok(mut t) = transforms.get_mut(e)
    {
        t.translation = p.pelvis.0 / r.body.scale;
        t.rotation = p.pelvis.1;
    }
    for (name, q) in p.rotations() {
        if let Some(e) = find(name)
            && let Ok(mut t) = transforms.get_mut(e)
        {
            t.rotation = q;
        }
    }
    // The hands round the bar (spec §14 Phase 4, 4N, the hands).
    let hands: Vec<_> = ocw_assets::rider::hand::HandShape::ALL
        .into_iter()
        .flat_map(|s| [(s, 0), (s, 1)])
        .filter_map(|(s, side)| Some((s, side, find(ocw_assets::rider::hand::node(s, side))?)))
        .collect();
    crate::riders::show_hands(&hands, p.hand_shapes, &mut visibility);
    // The saddle at the rider's height; the rear wheel turning.
    if let Some(i) = built.model.node(bike_nodes::SADDLE)
        && let Some(e) = bike_nodes.get(i)
        && let Ok(mut t) = transforms.get_mut(*e)
    {
        t.translation =
            built.model.nodes[i].translation + r.body.bike.seat_dir() * r.body.saddle_offset;
    }
    if let Some(e) = find(bike_nodes::WHEEL_REAR)
        && let Ok(mut t) = transforms.get_mut(e)
    {
        t.rotation = Quat::from_rotation_x(-r.crank * 2.6);
    }
}

/// The helmet's hook beside the mirror and the helmet on it while the
/// editor shows the bare head (spec §14 Phase 4, 4N Q28).
#[allow(clippy::too_many_arguments)] // a Bevy system: one parameter per resource
fn sync_helmet_hook(
    mut commands: Commands,
    view: Res<WorkshopView>,
    mut scene: ResMut<Scene>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<GearMaterial>>,
    mut std_materials: ResMut<Assets<StandardMaterial>>,
    mut state: Local<HookState>,
) {
    let Some(root) = scene.root.filter(|_| view.open) else {
        *state = (None, None);
        return;
    };
    let layout = ocw_assets::workshop::layout(view.bikes.len());
    let hook = layout.helmet_hook();
    // The peg (spawned with the room, despawned with it).
    if state.0.is_none_or(|e| commands.get_entity(e).is_err()) {
        let peg = commands
            .spawn((
                Mesh3d(meshes.add(Cylinder::new(0.012, 0.09))),
                MeshMaterial3d(std_materials.add(StandardMaterial {
                    base_color: Color::srgb(0.32, 0.3, 0.28),
                    metallic: 0.6,
                    perceptual_roughness: 0.4,
                    ..default()
                })),
                Transform::from_translation(hook + Vec3::X * 0.02)
                    .with_rotation(Quat::from_rotation_z(std::f32::consts::FRAC_PI_2 + 0.25)),
                ChildOf(root),
                layer(),
            ))
            .id();
        state.0 = Some(peg);
        state.1 = None;
    }
    let want = view.helmet_on_hook.clone();
    if state.1.as_ref().map(|(k, _)| k) == want.as_ref() {
        return;
    }
    if let Some((_, e)) = state.1.take() {
        commands.entity(e).try_despawn();
    }
    let Some(kit) = want else { return };
    let model = ocw_assets::shipped::rider_model();
    let ids: Vec<&str> = kit
        .iter()
        .map(String::as_str)
        .filter(|k| *k != ocw_assets::rider::HELMET_OFF)
        .collect();
    let shown = ocw_assets::rider::visible(&ocw_core::Character::default(), &ids);
    let Some((i, node)) = model.nodes.iter().enumerate().find(|(_, n)| {
        ocw_assets::helmet::Helmet::ALL
            .iter()
            .any(|h| h.node() == n.name && shown.contains(&h.node()))
    }) else {
        return;
    };
    let look = view.rider.as_ref().map(|r| r.look).unwrap_or_default();
    let colours = crate::riders::avatar_colours(ocw_core::RiderId(0), true, Some(&look));
    let ptr = model as *const Model as usize;
    let handles = scene
        .meshes
        .entry(ptr)
        .or_insert_with(|| upload(model, &mut meshes, true))
        .clone();
    let e = commands
        .spawn((
            hook_helmet_transform(model, i, hook, layout.bounds.1.x),
            Visibility::Inherited,
            ChildOf(root),
            layer(),
            HelmetOnHook,
        ))
        .id();
    // The shell's inside (bug 2026-11-17: hanging in front of the room the
    // helmet showed the wall through its face opening – the shell is drawn
    // from outside only, a head fills it on the rider): the dark liner.
    let liner = std_materials.add(StandardMaterial {
        base_color: Color::srgb(0.1, 0.1, 0.11),
        perceptual_roughness: 0.9,
        ..default()
    });
    for p in &node.primitives {
        // (The red fedora's felt crown too, spec 4C *Free kit items*.)
        let shell = &model.materials[p.material].name;
        if shell == "helmet"
            || shell == ocw_assets::helmet::FELT
            || shell == ocw_assets::helmet::FUR
        {
            commands.spawn((
                Mesh3d(meshes.add(plain_mesh(&inner_lining(p)))),
                MeshMaterial3d(liner.clone()),
                ChildOf(e),
                layer(),
            ));
        }
    }
    for (mesh, mat) in &handles[i] {
        let m = &model.materials[*mat];
        let material = part_material(
            &mut scene.materials,
            &mut materials,
            &m.name,
            &node.name,
            m.color,
            &colours,
        );
        commands.spawn((
            Mesh3d(mesh.clone()),
            MeshMaterial3d(material),
            ChildOf(e),
            layer(),
        ));
    }
    state.1 = Some((kit, e));
}

/// How helmet node `helmet` of the rider model hangs on its hook at
/// `hook` on the wall at x = `wall` (spec §14 Phase 4, 4N Q28; bug
/// 2026-11-17: it hung half in the wall): upright – the crown up, tipped
/// back towards the wall a little –, its front towards the room (−X), the
/// skull's centre 7 cm under the peg (the peg hidden in the shell), the
/// back of the shell (a TT helmet's tail too) against the wall.
pub fn hook_helmet_transform(model: &Model, helmet: usize, hook: Vec3, wall: f32) -> Transform {
    let head = model.node(ocw_assets::pose::nodes::HEAD).expect("a head");
    let skull = ocw_assets::rider::skull_centre() - Vec3::from(model.world(head).translation);
    let rot = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2) * Quat::from_rotation_x(0.35);
    // The shell's farthest point towards the wall, from the skull's centre.
    let back = model.nodes[helmet]
        .primitives
        .iter()
        .flat_map(|p| &p.positions)
        .map(|q| (rot * (Vec3::from(*q) - skull)).x)
        .fold(0.0f32, f32::max);
    let centre = Vec3::new(wall - 0.008 - back, hook.y - 0.07, hook.z);
    Transform::from_translation(centre - rot * skull).with_rotation(rot)
}

/// The inside of a single-sided shell: the same triangles turned (their
/// front faces and normals inwards), a hair inside it.
pub fn inner_lining(p: &Primitive) -> Primitive {
    let normals: Vec<[f32; 3]> = p.normals.iter().map(|n| [-n[0], -n[1], -n[2]]).collect();
    let positions = p
        .positions
        .iter()
        .zip(&normals)
        .map(|(q, n)| {
            [
                q[0] + n[0] * 0.001,
                q[1] + n[1] * 0.001,
                q[2] + n[2] * 0.001,
            ]
        })
        .collect();
    let indices = p
        .indices
        .chunks(3)
        .flat_map(|t| [t[0], t[2], t[1]])
        .collect();
    Primitive {
        material: p.material,
        positions,
        normals,
        indices,
        ..Default::default()
    }
}

/// A mesh of `p` with positions and normals only.
fn plain_mesh(p: &Primitive) -> Mesh {
    let mut m = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    m.insert_attribute(Mesh::ATTRIBUTE_POSITION, p.positions.clone());
    m.insert_attribute(Mesh::ATTRIBUTE_NORMAL, p.normals.clone());
    m.insert_indices(Indices::U32(p.indices.clone()));
    m
}

/// The hook's peg and the helmet on it (with the kit it shows).
type HookState = (Option<Entity>, Option<(Vec<String>, Entity)>);

/// The helmet hanging on its hook (tests).
#[derive(Component)]
pub struct HelmetOnHook;

/// Keeps the mirror camera at the reflection of the workshop camera.
fn place_mirror(
    view: Res<WorkshopView>,
    scene: Res<Scene>,
    mut cams: Query<(&mut Transform, &mut Projection, &mut Camera)>,
) {
    let Some(cam) = scene.mirror_cam else { return };
    let layout = ocw_assets::workshop::layout(view.bikes.len());
    let (glass, half) = layout.mirror_glass();
    let Ok((mut t, mut p, mut c)) = cams.get_mut(cam) else {
        return;
    };
    let Some(m) = mirror_cam(view.eye, glass, half) else {
        c.is_active = false;
        return;
    };
    // Only while the corner is in the picture.
    c.is_active = view.rider.is_some() || view.eye.distance(glass) < 5.0;
    *t = Transform::from_translation(m.eye).looking_to(Vec3::NEG_X, Vec3::Y);
    if let Projection::Perspective(pp) = &mut *p {
        pp.fov = m.fov;
        pp.near = m.near;
    }
    c.sub_camera_view = Some(m.sub);
}

const FOCUS: Color = Color::srgb(1.0, 0.78, 0.24);
/// The mark of the chosen tile or swatch (spec 4R): the UI font has no ✓
/// (U+2713), its square root sign (U+221A) is the closest check.
const CHECK: &str = "√";

/// What the picker panel is built from: the picker, the window's shape,
/// the scene's note shown in the panel (an upright window) and the tile
/// row's kept scroll position (logical px).
struct PickerLook<'a> {
    p: &'a PickerView,
    /// The UI's area (UI px).
    size: Vec2,
    /// The rows of a list that are shown.
    list: ListRoom,
    aspect: f32,
    note: Option<&'a str>,
    strip_offset: f32,
}

fn spawn_picker(
    commands: &mut Commands,
    panel: Entity,
    look: PickerLook,
    thumbs: &mut crate::thumbs::Thumbnails,
    images: &mut Assets<Image>,
) {
    let PickerLook {
        p,
        size,
        list: ListRoom { rows: list, card },
        aspect,
        note,
        strip_offset,
    } = look;
    let font = |vh: f32| TextFont {
        font_size: FontSize::VMin(vh),
        ..default()
    };
    // Tiles: the thumbnails' images (kept, or queued for rendering).
    let tile_images: Vec<Option<Handle<Image>>> = p
        .rows
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let shown = p
                .tiles
                .is_some_and(|t| i >= t.first && i < t.first + t.shown);
            r.thumb
                .as_ref()
                .filter(|_| shown)
                .map(|k| thumbs.image(k, images))
        })
        .collect();
    commands.entity(panel).with_children(|c| {
        if p.steps {
            // The dressing room's picker (4C *Dressing room*): ‹ › step to
            // the previous / next item of the body (Q / E, LB / RB) – the
            // menu's own arrows, no strip of tabs (the user, 2026-12-01).
            c.spawn(Node {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                column_gap: vh(0.8),
                ..default()
            })
            .with_children(|t| {
                let arrow = |t: &mut ChildSpawnerCommands, label: &str, e: WorkshopPointerEvent| {
                    let name = if e == WorkshopPointerEvent::SlotPrev {
                        "prev"
                    } else {
                        "next"
                    };
                    t.spawn((
                        TapTarget(name.to_string()),
                        Node {
                            width: px(44),
                            height: px(44),
                            flex_shrink: 0.0,
                            justify_content: JustifyContent::Center,
                            align_items: AlignItems::Center,
                            border_radius: BorderRadius::all(vh(0.9)),
                            ..default()
                        },
                        BackgroundColor(Color::srgba(1.0, 1.0, 1.0, 0.08)),
                        children![(
                            Text::new(label.to_string()),
                            TextFont {
                                font_size: FontSize::VMin(4.2),
                                ..default()
                            },
                            TextColor(FOCUS),
                        )],
                    ))
                    .observe(
                        move |click: On<PointerClick>, mut ptr: ResMut<WorkshopPointer>| {
                            if click.button == PointerButton::Primary {
                                ptr.0.push(e);
                            }
                        },
                    );
                };
                arrow(t, "‹", WorkshopPointerEvent::SlotPrev);
                t.spawn((
                    Node {
                        flex_grow: 1.0,
                        flex_shrink: 1.0,
                        ..default()
                    },
                    children![(
                        Text::new(p.title.clone()),
                        crate::font::heading(FontSize::VMin(4.2)),
                        TextColor(Color::WHITE),
                    )],
                ));
                arrow(t, "›", WorkshopPointerEvent::SlotNext);
            });
        } else {
            c.spawn((
                Text::new(p.title.clone()),
                crate::font::heading(FontSize::VMin(4.2)),
                TextColor(Color::WHITE),
            ));
        }
        if let Some(kept) = &p.kept_line {
            c.spawn((
                Node {
                    height: px(kept_line_height(kept, size)),
                    flex_shrink: 0.0,
                    overflow: Overflow::clip(),
                    ..default()
                },
                children![(
                    Text::new(p.subtitle.as_deref().or(note).unwrap_or_default()),
                    font(panel_layout::SUBTITLE),
                    TextColor(Color::srgb(0.75, 0.9, 0.8)),
                )],
            ));
        } else if let Some(s) = &p.subtitle {
            c.spawn((
                Text::new(s.clone()),
                font(2.0),
                TextColor(Color::srgb(0.75, 0.9, 0.8)),
            ));
        }
        if let Some(s) = &p.swatches {
            let (_, _, inner_w) = panel_room(p, aspect);
            spawn_swatches(c, s, inner_w);
        }
        if let Some(t) = p.tiles {
            spawn_tiles(c, p, t, aspect, strip_offset, &tile_images);
        }
        // The scene's note under the tiles (an upright window; elsewhere
        // it is at the bottom left, beside the panel).
        if let Some(n) = note.filter(|_| p.kept_line.is_none()) {
            c.spawn((
                Node {
                    margin: UiRect::top(vh(panel_layout::GAP)),
                    padding: UiRect::axes(vh(1.2), vh(0.6)),
                    border_radius: BorderRadius::all(vh(0.8)),
                    ..default()
                },
                BackgroundColor(Color::srgba(0.02, 0.03, 0.05, 0.6)),
                children![(
                    Text::new(n.to_string()),
                    font(panel_layout::NOTE),
                    TextColor(Color::WHITE),
                )],
            ));
        }
        let list = if p.tiles.is_some() { 0..0 } else { list };
        for (i, r) in p.rows.iter().enumerate().take(list.end).skip(list.start) {
            // (A list that starts further down names its first row's group:
            // the rows lie at the same height wherever it starts.)
            let group = if r.stepped && i == list.start {
                p.rows[..=i].iter().rev().find_map(|r| r.group.as_ref())
            } else {
                r.group.as_ref()
            };
            if let Some(g) = group.filter(|_| !p.keypad) {
                c.spawn((
                    Text::new(g.clone()),
                    font(2.4),
                    TextColor(Color::srgb(0.7, 0.72, 0.76)),
                ));
            }
            let focused = i == p.focus;
            if r.stepped {
                let mut row = c.spawn_empty();
                spawn_stepped_row(&mut row, i, r, focused, size, p.keypad);
                observe_list_row(&mut row, i);
                continue;
            }
            let mut row = c.spawn((
                Node {
                    padding: UiRect::axes(vh(1.2), vh(0.5)),
                    border: UiRect::all(vh(0.35)),
                    border_radius: BorderRadius::all(vh(0.8)),
                    justify_content: JustifyContent::SpaceBetween,
                    column_gap: vh(1.0),
                    min_height: px(48),
                    align_items: AlignItems::Center,
                    ..default()
                },
                BackgroundColor(if focused {
                    Color::srgba(1.0, 0.78, 0.24, 0.22)
                } else {
                    Color::srgba(1.0, 1.0, 1.0, 0.06)
                }),
                BorderColor::all(if focused { FOCUS } else { Color::NONE }),
                children![
                    (
                        Text::new(r.left.clone()),
                        font(2.0),
                        TextColor(Color::WHITE)
                    ),
                    (
                        Text::new(r.right.clone()),
                        font(2.0),
                        TextColor(if r.locked {
                            Color::srgb(0.75, 0.55, 0.55)
                        } else {
                            Color::srgb(1.0, 0.6, 0.7)
                        })
                    )
                ],
            ));
            observe_list_row(&mut row, i);
        }
        if p.keypad {
            spawn_number_keys(c, size);
        } else if p.tiles.is_none() && list.len() < p.rows.len() {
            spawn_more_rows(c, &list, p.rows.len(), size);
        }
        // Under the tiles the card is fitted to the room left in the panel
        // (bug 2026-11-17: the stand's card ran out at the panel's bottom).
        use panel_layout::*;
        let fitted = card.unwrap_or_else(|| fitted_card_with(p, aspect, note));
        // No room for any line: no empty card under the tiles.
        if fitted.is_empty() {
            return;
        }
        c.spawn((
            Node {
                margin: UiRect::top(vh(CARD_MARGIN)),
                padding: UiRect::all(vh(CARD_PAD)),
                flex_direction: FlexDirection::Column,
                row_gap: vh(CARD_GAP),
                border_radius: BorderRadius::all(vh(0.8)),
                ..default()
            },
            BackgroundColor(Color::srgba(1.0, 1.0, 1.0, 0.08)),
        ))
        .with_children(|d| {
            for (k, l) in fitted.iter().enumerate() {
                d.spawn((
                    Text::new(l.clone()),
                    font(if k == 0 && p.tiles.is_none() {
                        CARD_HEAD
                    } else {
                        CARD_TEXT
                    }),
                    TextColor(if l.ends_with("better") {
                        Color::srgb(0.55, 0.9, 0.6)
                    } else if l.ends_with("worse") {
                        Color::srgb(0.95, 0.6, 0.55)
                    } else {
                        Color::srgb(0.88, 0.9, 0.93)
                    }),
                ));
            }
        });
    });
}

/// Whether a pointer hovers: a mouse – never a finger. A finger is "over" a row only while it presses it; previewing
/// the row then rebuilt the panel under the finger, and its lift was no
/// click any more (4C *Race number*: the first tap on a row was lost).
fn hovers(p: &bevy::picking::events::Pointer) -> bool {
    !p.id.is_touch()
}

/// A list row's pointer: hovering focuses it, a click or a tap presses it.
fn observe_list_row(row: &mut EntityCommands, i: usize) {
    row.observe(
        move |over: On<PointerOver>, mut ptr: ResMut<WorkshopPointer>| {
            if hovers(&over.pointer) {
                ptr.0.push(WorkshopPointerEvent::Row(i));
            }
        },
    )
    .observe(|out: On<PointerOut>, mut ptr: ResMut<WorkshopPointer>| {
        if hovers(&out.pointer) {
            ptr.0.push(WorkshopPointerEvent::RowLeave);
        }
    })
    .insert(TapTarget(format!("row:{i}")));
    observe_press(row, WorkshopPointerEvent::RowClick(i));
}

/// A click or a tap on `button` is `e`, and not its row's too.
fn observe_press(button: &mut EntityCommands, e: WorkshopPointerEvent) {
    button.observe(
        move |mut click: On<PointerClick>, mut ptr: ResMut<WorkshopPointer>| {
            if click.button == PointerButton::Primary {
                click.propagate(false);
                ptr.0.push(e);
            }
        },
    );
}

/// The sizes (UI px) of the jersey designer's rows and keys: big enough
/// for a finger on a phone, growing with the window.
mod field_layout {
    use bevy::math::Vec2;
    /// ‹ › and a key of the on-screen keys.
    pub const BUTTON: f32 = 40.0;
    pub const KEY: f32 = 44.0;
    /// *Up* / *Down* under a list too long for the panel.
    pub const MORE: f32 = 40.0;
    /// The text (`vmin`: % of the window's smaller side).
    pub fn text(size: Vec2, vmin: f32) -> f32 {
        (size.min_element() * vmin / 100.0).max(12.0)
    }
    /// A row's height: two lines of text, whatever its value says – a
    /// value that wraps moves nothing below it.
    pub fn row_height(size: Vec2) -> f32 {
        (2.0 * text(size, 2.0) * super::panel_layout::LINE + 6.0).max(48.0)
    }
}

/// A small button of a list: its label, target name, size and event.
fn spawn_press(
    c: &mut ChildSpawnerCommands,
    label: &str,
    target: String,
    node: Node,
    font: f32,
    strong: bool,
    e: WorkshopPointerEvent,
) {
    let mut b = c.spawn((
        TapTarget(target),
        Node {
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
            border_radius: BorderRadius::all(px(6)),
            ..node
        },
        BackgroundColor(if strong {
            Color::srgba(1.0, 0.78, 0.24, 0.35)
        } else {
            Color::srgba(1.0, 1.0, 1.0, 0.1)
        }),
        children![(
            Text::new(label.to_string()),
            TextFont {
                font_size: FontSize::Px(font),
                ..default()
            },
            TextColor(if strong { Color::WHITE } else { FOCUS }),
        )],
    ));
    observe_press(&mut b, e);
}

/// A row of the jersey designer (4C *Race number*): the field's name, ‹
/// its value ›, and √ while the value is only a preview. The √'s place is
/// kept while there is none: › stays under the pointer (it moved aside at
/// the first press and the second one hit the √).
fn spawn_stepped_row(
    row: &mut EntityCommands,
    i: usize,
    r: &PickerRowView,
    focused: bool,
    size: Vec2,
    keypad: bool,
) {
    use field_layout::*;
    let font = TextFont {
        font_size: FontSize::Px(text(size, 2.0)),
        ..default()
    };
    let button = Node {
        width: px(BUTTON),
        height: px(BUTTON),
        flex_shrink: 0.0,
        ..default()
    };
    let sign = text(size, 3.0).max(20.0);
    row.insert((
        Node {
            padding: UiRect::axes(vh(1.2), px(1)),
            border: UiRect::all(px(2)),
            border_radius: BorderRadius::all(vh(0.8)),
            column_gap: px(6),
            height: px(field_layout::row_height(size)),
            flex_shrink: 0.0,
            align_items: AlignItems::Center,
            ..default()
        },
        BackgroundColor(if focused {
            Color::srgba(1.0, 0.78, 0.24, 0.22)
        } else {
            Color::srgba(1.0, 1.0, 1.0, 0.06)
        }),
        BorderColor::all(if focused { FOCUS } else { Color::NONE }),
    ))
    .with_children(|c| {
        c.spawn((
            Node {
                flex_grow: 1.0,
                flex_shrink: 1.0,
                flex_basis: px(0),
                min_width: px(0),
                ..default()
            },
            children![(
                Text::new(r.left.clone()),
                font.clone(),
                TextColor(Color::WHITE)
            )],
        ));
        spawn_press(
            c,
            "‹",
            format!("step:{i}:-"),
            button.clone(),
            sign,
            false,
            WorkshopPointerEvent::RowStep(i, -1),
        );
        c.spawn((
            Node {
                flex_grow: 1.0,
                flex_shrink: 1.0,
                flex_basis: px(0),
                min_width: px(0),
                justify_content: JustifyContent::Center,
                ..default()
            },
            children![(
                Text::new(r.right.clone()),
                font,
                TextLayout::justify(Justify::Center),
                TextColor(Color::srgb(1.0, 0.6, 0.7))
            )],
        ));
        spawn_press(
            c,
            "›",
            format!("step:{i}:+"),
            button.clone(),
            sign,
            false,
            WorkshopPointerEvent::RowStep(i, 1),
        );
        // The on-screen keys have their own OK.
        if r.previewed && !keypad {
            spawn_press(
                c,
                CHECK,
                format!("choose:{i}"),
                button,
                sign,
                true,
                WorkshopPointerEvent::RowClick(i),
            );
        } else {
            c.spawn(button);
        }
    });
}

/// The race number's on-screen keys ([`NumberKey::ROWS`]).
fn spawn_number_keys(c: &mut ChildSpawnerCommands, size: Vec2) {
    use field_layout::*;
    for keys in NumberKey::ROWS {
        c.spawn(Node {
            column_gap: px(5),
            flex_shrink: 0.0,
            ..default()
        })
        .with_children(|row| {
            for k in keys {
                spawn_press(
                    row,
                    &k.label(),
                    k.target(),
                    Node {
                        flex_grow: 1.0,
                        flex_basis: px(0),
                        height: px(KEY),
                        ..default()
                    },
                    text(size, 2.6).max(18.0),
                    *k == NumberKey::Ok,
                    WorkshopPointerEvent::Key(*k),
                );
            }
        });
    }
}

/// *Up* and *Down* under a list of which only `list` of `n` rows fit: a
/// page each. The place of the one that leads nowhere stays empty.
fn spawn_more_rows(
    c: &mut ChildSpawnerCommands,
    list: &std::ops::Range<usize>,
    n: usize,
    size: Vec2,
) {
    use field_layout::*;
    c.spawn(Node {
        column_gap: px(5),
        flex_shrink: 0.0,
        ..default()
    })
    .with_children(|row| {
        for (label, to) in [
            (
                "Up",
                (list.start > 0).then(|| list.start.saturating_sub(list.len())),
            ),
            (
                "Down",
                (list.end < n).then(|| (list.end + list.len()).min(n) - 1),
            ),
        ] {
            let node = Node {
                flex_grow: 1.0,
                flex_basis: px(0),
                height: px(MORE),
                ..default()
            };
            let Some(to) = to else {
                row.spawn(node);
                continue;
            };
            spawn_press(
                row,
                label,
                format!("more:{}", label.to_lowercase()),
                node,
                text(size, 2.0),
                false,
                WorkshopPointerEvent::RowShow(to),
            );
        }
    });
}

/// The height (UI px) of the line kept under the title for `text` in a UI
/// area of `size` px: at least one line, the same whatever stands there.
fn kept_line_height(text: &str, size: Vec2) -> f32 {
    use panel_layout::*;
    let (w, h) = (size.x.max(1.0), size.y.max(1.0));
    let (vh, font) = (h / 100.0, w.min(h) * SUBTITLE / 100.0);
    let outer_w = if w < h {
        w * 0.96
    } else {
        w * WIDTH_VW / 100.0
    };
    let inner_w = outer_w - 2.0 * (PAD_X + BORDER) * vh;
    wrapped_lines(text, inner_w.max(font), font) as f32 * font * LINE
}

/// What of a list picker the panel shows.
#[derive(Debug, Clone, PartialEq)]
pub struct ListRoom {
    /// The rows shown, the focused one among them.
    pub rows: std::ops::Range<usize>,
    /// The card's lines that fit; `None`: the whole card.
    pub card: Option<Vec<String>>,
}

/// How many rows of a list fit the panel in a UI area of `size` px (4C
/// *Race number*: on an upright phone the last rows of the jersey designer
/// lay below the panel, the race number among them). Only the designer's
/// lists are measured; the others show eight rows round the focus. `from`
/// is the first row shown before: the list moves no further than the
/// focused row needs, so a press on a row leaves it under the pointer.
pub fn list_room(p: &PickerView, size: Vec2, from: usize) -> ListRoom {
    use panel_layout::*;
    let n = p.rows.len();
    if p.tiles.is_some() || !p.rows.iter().any(|r| r.stepped) {
        const SHOWN: usize = 8;
        let start = p
            .focus
            .saturating_sub(SHOWN / 2)
            .min(n.saturating_sub(SHOWN));
        return ListRoom {
            rows: start..(start + SHOWN).min(n),
            card: None,
        };
    }
    let around_focus = |shown: usize| {
        let shown = shown.clamp(1, n);
        let focus = p.focus.min(n - 1);
        let start = from
            .min(n - shown)
            .clamp((focus + 1).saturating_sub(shown), focus);
        start..start + shown
    };
    let (w, h) = (size.x.max(1.0), size.y.max(1.0));
    let (vh, vmin) = (h / 100.0, w.min(h) / 100.0);
    let upright = w < h;
    let (outer_h, outer_w) = if upright {
        (h * (1.0 - PORTRAIT_PANEL_TOP - 0.065), w * 0.96)
    } else {
        (h * (1.0 - (TOP + BOTTOM) / 100.0), w * WIDTH_VW / 100.0)
    };
    let inner_h = outer_h - 2.0 * (PAD_Y + BORDER) * vh;
    let inner_w = outer_w - 2.0 * (PAD_X + BORDER) * vh;
    let gap = GAP * vh;
    // Lines of `text` at `font` px in `width` px, in px.
    let lines = |text: &str, width: f32, font: f32| {
        wrapped_lines(text, width.max(font), font) as f32 * font * LINE
    };
    let mut used = if p.steps {
        lines(&p.title, inner_w - 100.0, TITLE * vmin).max(44.0)
    } else {
        lines(&p.title, inner_w, TITLE * vmin)
    };
    used += gap
        + match (&p.kept_line, &p.subtitle) {
            (Some(kept), _) => kept_line_height(kept, size),
            (None, Some(sub)) => lines(sub, inner_w, SUBTITLE * vmin),
            (None, None) => 0.0,
        };
    let row = field_layout::row_height(size) + gap;
    let rows = if p.keypad {
        used += NumberKey::ROWS.len() as f32 * (field_layout::KEY + gap);
        p.focus.min(n.saturating_sub(1))..(p.focus + 1).min(n)
    } else {
        used += p
            .rows
            .iter()
            .filter(|r| r.group.is_some())
            .map(|_| gap + 2.4 * vmin * LINE)
            .sum::<f32>();
        let fit = |room: f32| (room / row).floor().max(0.0) as usize;
        if fit(inner_h - used) >= n {
            0..n
        } else {
            used += field_layout::MORE + gap;
            around_focus(fit(inner_h - used).max(2))
        }
    };
    used += rows.len() as f32 * row;
    // The card's lines that fit under it.
    let mut room = inner_h - used - gap - (CARD_MARGIN + 2.0 * CARD_PAD) * vh;
    let card_w = inner_w - 2.0 * CARD_PAD * vh;
    let mut card = Vec::new();
    for (k, l) in p.detail.iter().enumerate() {
        let font = if k == 0 { CARD_HEAD } else { CARD_TEXT } * vmin;
        let tall = lines(l, card_w, font) + if k == 0 { 0.0 } else { CARD_GAP * vh };
        if tall > room {
            break;
        }
        room -= tall;
        card.push(l.clone());
    }
    ListRoom {
        rows,
        card: Some(card),
    }
}

/// The picker panel's layout (vh): its top and bottom margins, padding,
/// border, width (vw) and the gap between its children; the fonts and
/// spacing of the tiles and of the card. [`fitted_card`] estimates the
/// panel's content with them.
mod panel_layout {
    pub const TOP: f32 = 8.5;
    pub const BOTTOM: f32 = 8.0;
    pub const PAD_X: f32 = 2.0;
    pub const PAD_Y: f32 = 1.6;
    pub const BORDER: f32 = 0.3;
    pub const WIDTH_VW: f32 = 40.0;
    pub const GAP: f32 = 0.6;
    pub const TITLE: f32 = 4.2;
    pub const SUBTITLE: f32 = 2.0;
    pub const MORE: f32 = 1.8;
    pub const GRID_GAP: f32 = 0.8;
    pub const TILE_PAD: f32 = 0.5;
    pub const TILE_BORDER: f32 = 0.35;
    pub const TILE_GAP: f32 = 0.2;
    pub const TILE_NAME: f32 = 1.75;
    pub const TILE_GAIN: f32 = 1.5;
    pub const TILE_FOOT: f32 = 1.6;
    pub const CARD_MARGIN: f32 = 1.0;
    pub const CARD_PAD: f32 = 1.2;
    pub const CARD_GAP: f32 = 0.4;
    pub const CARD_HEAD: f32 = 2.6;
    pub const CARD_TEXT: f32 = 2.2;
    /// The scene's note in the panel (an upright window).
    pub const NOTE: f32 = 2.2;
    /// The swiped row (4G *A row that swipes*): a tile's width and the gap
    /// in % of the row – three tiles and a cut-off fourth at the edge
    /// show that there is more –, and the dots under it.
    pub const STRIP_TILE_PCT: f32 = 29.0;
    pub const STRIP_GAP_PCT: f32 = 2.0;
    pub const DOT: f32 = 0.9;
    /// The swatch row (4N Q30 (a)): its label, the swatches' gap, their
    /// largest and smallest size (smaller rows wrap) and the outline.
    pub const SWATCH_LABEL: f32 = 1.9;
    pub const SWATCH_GAP: f32 = 0.6;
    pub const SWATCH_MAX: f32 = 5.0;
    pub const SWATCH_MIN: f32 = 3.0;
    pub const SWATCH_OUTLINE: f32 = 0.45;
    /// Bevy's line height (of the font size) and the UI font's advance.
    pub const LINE: f32 = 1.2;
    pub const ADVANCE: f32 = 0.6;
}

/// Lines `text` takes in `width` (vh) at font `font` (vh): words wrapped
/// greedily (the UI font is monospaced), a too long word on its own.
pub fn wrapped_lines(text: &str, width: f32, font: f32) -> usize {
    let chars = ((width / (font * panel_layout::ADVANCE)).floor() as usize).max(1);
    let mut lines = 1;
    let mut used = 0;
    for word in text.split_whitespace() {
        let n = word.chars().count();
        if used > 0 && used + 1 + n > chars {
            lines += 1;
            used = 0;
        }
        used += if used > 0 { 1 + n } else { n };
        while used > chars {
            lines += 1;
            used -= chars;
        }
    }
    lines
}

/// The height (vh) of `lines` lines at `font`.
fn text_vh(lines: usize, font: f32) -> f32 {
    lines as f32 * font * panel_layout::LINE
}

/// The picker panel's height above the card (vh) in a window of `aspect`:
/// the title, the line under it and, with tiles, the grid with its "More"
/// lines – as the panel lays them out – and the panel's inner height and
/// width.
pub fn panel_room(p: &PickerView, aspect: f32) -> (f32, f32, f32) {
    use panel_layout::*;
    let inner_h = 100.0 - TOP - BOTTOM - 2.0 * (PAD_Y + BORDER);
    let inner_w = WIDTH_VW * aspect - 2.0 * (PAD_X + BORDER);
    let mut used = text_vh(wrapped_lines(&p.title, inner_w, TITLE), TITLE);
    if let Some(sub) = &p.subtitle {
        used += GAP + text_vh(wrapped_lines(sub, inner_w, SUBTITLE), SUBTITLE);
    }
    if let Some(s) = &p.swatches {
        let (size, rows) = swatch_layout(s.colours.len(), inner_w);
        used += GAP
            + text_vh(wrapped_lines(&s.label, inner_w, SWATCH_LABEL), SWATCH_LABEL)
            + GAP
            + rows as f32 * size
            + SWATCH_GAP * rows.saturating_sub(1) as f32;
    }
    if let Some(t) = p.tiles {
        if t.first > 0 {
            used += GAP + text_vh(1, MORE);
        }
        let strip = tile_strip(&t, p.rows.len(), aspect);
        let cols = t.cols.max(1) as f32;
        let tile_w = if strip {
            inner_w * STRIP_TILE_PCT / 100.0
        } else {
            inner_w * (100.0 - 2.5 * (cols - 1.0)) / cols / 100.0
        };
        let text_w = tile_w - 2.0 * (TILE_PAD + TILE_BORDER);
        let tile_h = |r: &PickerRowView| {
            let pic = text_w / tile_picture_aspect(r);
            let foot = [r.weight.as_str(), r.right.as_str()]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" · ");
            let mut h = 2.0 * (TILE_PAD + TILE_BORDER)
                + pic
                + TILE_GAP
                + text_vh(wrapped_lines(&r.left, text_w, TILE_NAME), TILE_NAME)
                + TILE_GAP
                + text_vh(wrapped_lines(&foot, text_w, TILE_FOOT), TILE_FOOT);
            if !r.gain.is_empty() {
                h += TILE_GAP + text_vh(wrapped_lines(&r.gain, text_w, TILE_GAIN), TILE_GAIN);
            }
            h
        };
        let shown: Vec<&PickerRowView> = p.rows.iter().skip(t.first).take(t.shown).collect();
        // The swiped row: one row of all tiles and the dots under it.
        let per_row = if strip {
            shown.len().max(1)
        } else {
            t.cols.max(1)
        };
        let rows: Vec<f32> = shown
            .chunks(per_row)
            .map(|row| row.iter().map(|r| tile_h(r)).fold(0.0, f32::max))
            .collect();
        if strip {
            used += GAP + DOT;
        }
        if !rows.is_empty() {
            used += GAP + rows.iter().sum::<f32>() + GRID_GAP * (rows.len() - 1) as f32;
        }
        if t.first + t.shown < p.rows.len() {
            used += GAP + text_vh(1, MORE);
        }
    }
    (used, inner_h, inner_w)
}

/// The card as shown (the compare card while a part is pinned; bug
/// 2026-11-17: under the tiles the card ran out at the panel's bottom):
/// with tiles, the card's lines – in their order of importance, the app
/// puts the benefit and the bike first – that fit the room left under the
/// grid, all in the card's text size; a line that does not fit is left
/// out (a shorter one after it may still fit). Under a list the card is
/// shown whole.
pub fn fitted_card(p: &PickerView, aspect: f32) -> Vec<String> {
    fitted_card_with(p, aspect, None)
}

/// [`fitted_card`] with the scene's note in the panel under the tiles (an
/// upright window): the card gets the room left under it.
pub fn fitted_card_with(p: &PickerView, aspect: f32, note: Option<&str>) -> Vec<String> {
    use panel_layout::*;
    let card = p.compare.as_ref().unwrap_or(&p.detail);
    if p.tiles.is_none() {
        return card.clone();
    }
    let (mut used, inner_h, inner_w) = panel_room(p, aspect);
    if let Some(n) = note {
        used += GAP + 1.2 + text_vh(wrapped_lines(n, inner_w - 2.4, NOTE), NOTE);
    }
    let text_w = inner_w - 2.0 * CARD_PAD;
    // Half a line to spare: the estimate never cuts the card.
    let mut room =
        inner_h - used - GAP - CARD_MARGIN - 2.0 * CARD_PAD - text_vh(1, CARD_TEXT) * 0.5;
    let mut out = Vec::new();
    for line in card {
        // Under the tiles every line in the card's text size (the name is
        // on the focused tile).
        let font = CARD_TEXT;
        let gap = if out.is_empty() { 0.0 } else { CARD_GAP };
        let h = gap + text_vh(wrapped_lines(line, text_w, font), font);
        if h <= room {
            room -= h;
            out.push(line.clone());
        }
    }
    out
}

/// Width over height of a tile's picture (spec 4G *Tiles*): the
/// thumbnail's own aspect – the part's 2 : 1 ([`crate::thumbs::THUMB_SIZE`]),
/// the rider's square (4N) –, so the tile shows the whole rendering,
/// neither cropped nor stretched; a swatch is square, a tile without a
/// picture keeps the parts' room.
pub fn tile_picture_aspect(r: &PickerRowView) -> f32 {
    match (&r.thumb, r.swatch) {
        (Some(k), _) => k.aspect(),
        (None, Some(_)) => 1.0,
        (None, None) => crate::thumbs::THUMB_SIZE.x as f32 / crate::thumbs::THUMB_SIZE.y as f32,
    }
}

/// The swatch row's layout in a panel `inner_w` (vh) wide: the swatches'
/// size (vh, square) and the rows they take – one row of up to
/// [`panel_layout::SWATCH_MAX`] each while it fits, else rows of the
/// smallest size that still takes a finger or a click.
pub fn swatch_layout(n: usize, inner_w: f32) -> (f32, usize) {
    use panel_layout::*;
    if n == 0 {
        return (0.0, 0);
    }
    let one_row = (inner_w - SWATCH_GAP * (n - 1) as f32) / n as f32;
    if one_row >= SWATCH_MIN {
        return (one_row.min(SWATCH_MAX), 1);
    }
    let per_row = (((inner_w + SWATCH_GAP) / (SWATCH_MIN + SWATCH_GAP)).floor() as usize).max(1);
    (SWATCH_MIN, n.div_ceil(per_row))
}

/// The swatch row above a kit picker's tiles (4N Q30 (a)): its label,
/// then each colour as a square swatch, the selected one outlined (in the
/// focus colour while the row has the focus); hovering selects, a click
/// or a tap applies.
fn spawn_swatches(c: &mut ChildSpawnerCommands, s: &SwatchRowView, inner_w: f32) {
    use panel_layout::*;
    let (size, _) = swatch_layout(s.colours.len(), inner_w);
    c.spawn((
        Text::new(s.label.clone()),
        TextFont {
            font_size: FontSize::VMin(SWATCH_LABEL),
            ..default()
        },
        TextColor(if s.focused {
            FOCUS
        } else {
            Color::srgb(0.85, 0.87, 0.9)
        }),
    ));
    c.spawn(Node {
        flex_direction: FlexDirection::Row,
        flex_wrap: FlexWrap::Wrap,
        column_gap: vh(SWATCH_GAP),
        row_gap: vh(SWATCH_GAP),
        ..default()
    })
    .with_children(|row| {
        for (i, colour) in s.colours.iter().enumerate() {
            let [r, g, b] = colour.channels();
            let selected = i == s.selected;
            row.spawn((
                Node {
                    width: vh(size),
                    height: vh(size),
                    border: UiRect::all(vh(SWATCH_OUTLINE)),
                    border_radius: BorderRadius::all(vh(0.6)),
                    padding: UiRect::all(vh(SWATCH_OUTLINE * 0.6)),
                    ..default()
                },
                // The chosen swatch has the solid frame; the selected one,
                // while it is another, a lighter outline (a preview, 4R).
                BorderColor::all(match (selected, s.focused, i == s.chosen) {
                    (true, true, true) => FOCUS,
                    (true, true, false) => FOCUS.with_alpha(0.55),
                    (_, _, true) => Color::WHITE,
                    (true, false, false) => Color::srgba(1.0, 1.0, 1.0, 0.55),
                    _ => Color::srgba(1.0, 1.0, 1.0, 0.18),
                }),
                BackgroundColor(Color::NONE),
            ))
            .with_children(|sw| {
                let mut inner = sw.spawn((
                    Node {
                        width: percent(100),
                        height: percent(100),
                        border_radius: BorderRadius::all(vh(0.35)),
                        justify_content: JustifyContent::Center,
                        align_items: AlignItems::Center,
                        ..default()
                    },
                    BackgroundColor(Color::srgb_u8(r, g, b)),
                ));
                // The chosen colour's ✓ (the standard one's "std" stays).
                if i == s.chosen && s.standard != Some(i) {
                    let [lr, lg, lb] = [r, g, b].map(f32::from);
                    let light = 0.299 * lr + 0.587 * lg + 0.114 * lb < 128.0;
                    inner.with_children(|m| {
                        m.spawn((
                            Text::new(CHECK),
                            TextFont {
                                font_size: FontSize::VMin(size * 0.45),
                                ..default()
                            },
                            TextColor(if light {
                                Color::srgb(0.9, 0.9, 0.9)
                            } else {
                                Color::srgb(0.15, 0.15, 0.17)
                            }),
                        ));
                    });
                }
                // The standard colour's mark, light on dark colours.
                if s.standard == Some(i) {
                    let [lr, lg, lb] = [r, g, b].map(f32::from);
                    let light = 0.299 * lr + 0.587 * lg + 0.114 * lb < 128.0;
                    inner.with_children(|m| {
                        m.spawn((
                            Text::new("std"),
                            TextFont {
                                font_size: FontSize::VMin(size * 0.3),
                                ..default()
                            },
                            TextColor(if light {
                                Color::srgb(0.9, 0.9, 0.9)
                            } else {
                                Color::srgb(0.15, 0.15, 0.17)
                            }),
                        ));
                    });
                }
            })
            .observe(
                move |over: On<PointerOver>, mut ptr: ResMut<WorkshopPointer>| {
                    if hovers(&over.pointer) {
                        ptr.0.push(WorkshopPointerEvent::Swatch(i));
                    }
                },
            )
            .insert(TapTarget(format!("swatch:{i}")))
            .observe(
                move |click: On<PointerClick>, mut ptr: ResMut<WorkshopPointer>| {
                    if click.button == PointerButton::Primary {
                        ptr.0.push(WorkshopPointerEvent::SwatchClick(i));
                    }
                },
            );
        }
    });
}

/// The picker's tiles (spec 4B *Tiles*): the shown rows of the grid, each
/// a thumbnail of the part, its name, its gain and weight against the
/// slot's base part and its badge (equipped, owned, price, lock).
///
/// Tiles that do not fit the grid's rows lie in one row that swipes
/// ([`tile_strip`], 4G *A row that swipes*): narrower tiles, so a cut-off
/// one at the edge shows there is more, and a dot per tile under the row
/// (lit while in view); `strip_offset` is the row's kept scroll position.
fn spawn_tiles(
    c: &mut ChildSpawnerCommands,
    p: &PickerView,
    t: TilesView,
    aspect: f32,
    strip_offset: f32,
    images: &[Option<Handle<Image>>],
) {
    use crate::workshop_strip::{StripDot, TileStripNode};
    use panel_layout::{DOT, STRIP_GAP_PCT, STRIP_TILE_PCT};
    let strip = tile_strip(&t, p.rows.len(), aspect);
    let font = |vh: f32| TextFont {
        font_size: FontSize::VMin(vh),
        ..default()
    };
    let dim = Color::srgb(0.7, 0.72, 0.76);
    if t.first > 0 {
        c.spawn((Text::new("More above"), font(1.8), TextColor(dim)));
    }
    let cols = t.cols.max(1) as f32;
    let mut grid = c.spawn(if strip {
        Node {
            width: percent(100),
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::NoWrap,
            align_items: AlignItems::Stretch,
            column_gap: percent(STRIP_GAP_PCT),
            overflow: Overflow::scroll_x(),
            flex_shrink: 0.0,
            ..default()
        }
    } else {
        Node {
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::Wrap,
            column_gap: vh(0.8),
            row_gap: vh(0.8),
            ..default()
        }
    });
    if strip {
        grid.insert((TileStripNode, ScrollPosition(Vec2::new(strip_offset, 0.0))));
    }
    grid.with_children(|g| {
        // While the swatch row above has the focus no tile shows it.
        let on_swatches = p.swatches.as_ref().is_some_and(|s| s.focused);
        for (i, r) in p.rows.iter().enumerate().skip(t.first).take(t.shown) {
            let focused = i == p.focus && !on_swatches;
            let gain_colour = if r.gain.starts_with('+') {
                Color::srgb(0.6, 0.92, 0.65)
            } else if r.gain.starts_with('−') {
                Color::srgb(0.95, 0.65, 0.6)
            } else {
                Color::srgb(0.85, 0.87, 0.9)
            };
            let mut tile = g.spawn((
                Node {
                    width: percent(if strip {
                        STRIP_TILE_PCT
                    } else {
                        (100.0 - 2.5 * (cols - 1.0)) / cols
                    }),
                    flex_shrink: 0.0,
                    flex_direction: FlexDirection::Column,
                    padding: UiRect::all(vh(0.5)),
                    border: UiRect::all(vh(0.35)),
                    border_radius: BorderRadius::all(vh(0.8)),
                    row_gap: vh(0.2),
                    min_height: px(48),
                    overflow: Overflow::clip(),
                    ..default()
                },
                BackgroundColor(if focused {
                    Color::srgba(1.0, 0.78, 0.24, 0.22)
                } else {
                    Color::srgba(1.0, 1.0, 1.0, 0.06)
                }),
                // The chosen tile: a solid frame (white; the focus colour
                // while focused); a previewed one: a lighter outline
                // (spec 4R).
                BorderColor::all(match (focused, r.chosen) {
                    (true, true) => FOCUS,
                    (true, false) if r.previewed => FOCUS.with_alpha(0.55),
                    (true, false) => FOCUS,
                    (false, true) => Color::WHITE,
                    (false, false) => Color::NONE,
                }),
            ));
            tile.with_children(|tile| {
                let mut pic = tile.spawn((
                    Node {
                        width: percent(100),
                        // The whole thumbnail, neither cropped nor
                        // stretched: its own aspect (tile_picture_aspect).
                        aspect_ratio: Some(tile_picture_aspect(r)),
                        border_radius: BorderRadius::all(vh(0.5)),
                        ..default()
                    },
                    // Darker than the rendered background until it fills in.
                    BackgroundColor(Color::srgb(0.16, 0.16, 0.17)),
                ));
                if let Some(Some(img)) = images.get(i) {
                    pic.insert(ImageNode::new(img.clone()));
                } else if let Some(c) = r.swatch {
                    let [red, g, b] = c.channels();
                    pic.insert(BackgroundColor(Color::srgb_u8(red, g, b)));
                }
                tile.spawn((
                    Text::new(if r.chosen {
                        format!("{CHECK} {}", r.left)
                    } else {
                        r.left.clone()
                    }),
                    font(1.75),
                    TextColor(Color::WHITE),
                ));
                if r.previewed {
                    tile.spawn((
                        Text::new("preview"),
                        font(1.5),
                        TextColor(Color::srgb(0.75, 0.9, 0.8)),
                    ));
                }
                if !r.gain.is_empty() {
                    tile.spawn((Text::new(r.gain.clone()), font(1.5), TextColor(gain_colour)));
                }
                let mut foot: Vec<&str> = Vec::new();
                if !r.weight.is_empty() {
                    foot.push(&r.weight);
                }
                if !r.right.is_empty() {
                    foot.push(&r.right);
                }
                tile.spawn((
                    Text::new(foot.join(" · ")),
                    font(1.6),
                    TextColor(if r.locked {
                        Color::srgb(0.75, 0.55, 0.55)
                    } else {
                        Color::srgb(1.0, 0.6, 0.7)
                    }),
                ));
            });
            observe_tile(&mut tile, i);
        }
    });
    if t.first + t.shown < p.rows.len() {
        c.spawn((Text::new("More below"), font(1.8), TextColor(dim)));
    }
    // The swiped row's dots: one per tile, lit while it is in view (the
    // row's glue sets their light as it scrolls).
    if strip {
        c.spawn(Node {
            width: percent(100),
            flex_direction: FlexDirection::Row,
            justify_content: JustifyContent::Center,
            column_gap: vh(DOT * 0.8),
            ..default()
        })
        .with_children(|d| {
            for i in 0..t.shown.min(p.rows.len()) {
                d.spawn((
                    Node {
                        width: vh(DOT),
                        height: vh(DOT),
                        border_radius: BorderRadius::all(vh(DOT / 2.0)),
                        ..default()
                    },
                    BackgroundColor(Color::srgba(1.0, 1.0, 1.0, 0.22)),
                    StripDot(t.first + i),
                ));
            }
        });
    }
}

/// A picker tile's pointer (spec 4R): hovering previews it, leaving ends
/// the preview, a click or a tap chooses it – not while a press on the
/// swiped row is held (no previews under the swiping finger) and not at
/// the release of a swipe (4G *A row that swipes*).
pub(crate) fn observe_tile(tile: &mut EntityCommands, i: usize) {
    use crate::workshop_strip::TileStripState;
    tile.observe(
        move |over: On<PointerOver>,
              strip: Option<Res<TileStripState>>,
              mut ptr: ResMut<WorkshopPointer>| {
            if hovers(&over.pointer) && !strip.is_some_and(|s| s.blocks_hover()) {
                ptr.0.push(WorkshopPointerEvent::Row(i));
            }
        },
    )
    .observe(|out: On<PointerOut>, mut ptr: ResMut<WorkshopPointer>| {
        if hovers(&out.pointer) {
            ptr.0.push(WorkshopPointerEvent::RowLeave);
        }
    })
    .insert(TapTarget(format!("row:{i}")))
    .observe(
        move |click: On<PointerClick>,
              strip: Option<Res<TileStripState>>,
              mut ptr: ResMut<WorkshopPointer>| {
            if click.button == PointerButton::Primary && !strip.is_some_and(|s| s.blocks_tap()) {
                ptr.0.push(WorkshopPointerEvent::RowClick(i));
            }
        },
    );
}

fn spawn_dialog(commands: &mut Commands, root: Entity, d: &DialogView) {
    let font = |vh: f32| TextFont {
        font_size: FontSize::VMin(vh),
        ..default()
    };
    commands.entity(root).with_children(|c| {
        c.spawn((
            Node {
                width: vh(90.0),
                max_width: vw(90.0),
                padding: UiRect::all(vh(3.0)),
                flex_direction: FlexDirection::Column,
                row_gap: vh(1.4),
                border: UiRect::all(vh(0.3)),
                border_radius: BorderRadius::all(vh(1.5)),
                ..default()
            },
            BackgroundColor(Color::srgba(0.02, 0.03, 0.05, 0.95)),
            BorderColor::all(Color::srgba(1.0, 1.0, 1.0, 0.3)),
        ))
        .with_children(|b| {
            b.spawn((
                Text::new(d.title.clone()),
                crate::font::heading(FontSize::VMin(4.4)),
                TextColor(Color::WHITE),
            ));
            b.spawn((
                Text::new(d.text.clone()),
                font(3.0),
                TextColor(Color::srgb(0.8, 0.82, 0.86)),
            ));
            for (i, label) in d.buttons.iter().enumerate() {
                let focused = i == d.focus;
                b.spawn((
                    Node {
                        padding: UiRect::axes(vh(2.0), vh(0.8)),
                        border: UiRect::all(vh(0.45)),
                        border_radius: BorderRadius::all(vh(1.0)),
                        min_height: px(48),
                        align_items: AlignItems::Center,
                        ..default()
                    },
                    BackgroundColor(if focused {
                        Color::srgba(1.0, 0.78, 0.24, 0.22)
                    } else {
                        Color::srgba(1.0, 1.0, 1.0, 0.07)
                    }),
                    BorderColor::all(if focused { FOCUS } else { Color::NONE }),
                    children![(Text::new(label.clone()), font(3.6), TextColor(Color::WHITE))],
                ))
                .insert(TapTarget(format!("button:{i}")))
                .observe(
                    move |click: On<PointerClick>, mut ptr: ResMut<WorkshopPointer>| {
                        if click.button == PointerButton::Primary {
                            ptr.0.push(WorkshopPointerEvent::Button(i));
                        }
                    },
                );
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The loading strip has the keys (spec 3.2.8): what the room says about
    /// them, and the focused marker's name, are not shown under it.
    #[test]
    fn the_rooms_hints_go_under_the_loading_strip() {
        let mut app = App::new();
        app.init_resource::<crate::menu::MenuView>()
            .add_systems(Update, quiet_bars);
        let bar = app.world_mut().spawn((Node::default(), HintBar)).id();
        let ring = app.world_mut().spawn((Node::default(), Markers)).id();
        let name = app.world_mut().spawn((Node::default(), FocusLabel)).id();
        let mut shown = |strip: bool| {
            *app.world_mut().resource_mut::<crate::menu::MenuView>() = crate::menu::MenuView {
                open: strip,
                strip: strip.then(Default::default),
                ..default()
            };
            app.update();
            [bar, ring, name].map(|e| app.world().get::<Node>(e).unwrap().display)
        };
        assert_eq!(shown(false), [Display::Flex; 3]);
        assert_eq!(shown(true), [Display::None; 3]);
        // (The name comes back as the room draws it.)
        assert_eq!(shown(false), [Display::Flex, Display::Flex, Display::None]);
    }

    /// The start room at its list has no hint, and a rider without an
    /// account no hearts: no empty bar is drawn for them.
    #[test]
    fn a_bar_without_words_is_not_shown() {
        let mut app = App::new();
        app.insert_resource(WorkshopView::default())
            .add_systems(Update, quiet_bars);
        let bar = app.world_mut().spawn((Node::default(), HintBar)).id();
        let ring = app.world_mut().spawn((Node::default(), Markers)).id();
        let top = app.world_mut().spawn((Node::default(), StatusBar)).id();
        let mut shown = |hint: &str, hearts: &str| {
            let mut v = app.world_mut().resource_mut::<WorkshopView>();
            (v.hint, v.status, v.hearts) = (hint.into(), String::new(), hearts.into());
            app.update();
            [bar, ring, top].map(|e| app.world().get::<Node>(e).unwrap().display)
        };
        use Display::{Flex, None};
        assert_eq!(shown("", ""), [None, Flex, None]);
        assert_eq!(shown("Enter: go", "12"), [Flex, Flex, Flex]);
    }

    /// The phone's memory budget (spec 4C; the user's iPhone, 2026-12-02:
    /// "the dressing room still crashes on ios"): on WebGL 2 the mirror's
    /// image at most 480 px tall and without MSAA, the scene's camera with
    /// the preset's MSAA (Low: none); the desktop as before up to 1080 px.
    #[test]
    fn a_phone_draws_the_mirror_small_and_without_msaa() {
        use bevy::render::view::Msaa;
        // An iPhone's canvas at 1.5 × (1266 px) and at 3 × (2532 px).
        assert_eq!(mirror_height(1266, true), 480);
        assert_eq!(mirror_height(2532, true), 480);
        assert_eq!(mirror_height(720, false), 360);
        assert_eq!(mirror_height(2880, false), 1080);
        assert_eq!(mirror_height(40, true), 64);
        assert_eq!(
            scene_msaa(Some(Msaa::Off), true),
            (Msaa::Off, Msaa::Off),
            "Low"
        );
        assert_eq!(
            scene_msaa(Some(Msaa::Sample4), true),
            (Msaa::Off, Msaa::Off),
            "WebGL 2: never MSAA (4Q, the phone's memory)"
        );
        assert_eq!(scene_msaa(None, true), (Msaa::Off, Msaa::Off));
        assert_eq!(
            scene_msaa(Some(Msaa::Sample4), false),
            (Msaa::Sample4, Msaa::Sample4)
        );
        assert_eq!(scene_msaa(None, false).0, Msaa::default());
    }

    /// The workshop app on WebGL 2 (4Q, the phone's memory): one light
    /// cluster per scene camera, so no light is dropped; elsewhere Bevy's
    /// clusters as before.
    #[test]
    fn webgl2_draws_the_room_with_one_light_cluster() {
        assert!(matches!(
            scene_clusters(true),
            Some(bevy::light::cluster::ClusterConfig::Single)
        ));
        assert!(scene_clusters(false).is_none());
    }

    /// Regression (the user's iPhone, 2026-12-02: "when the torso is
    /// rotated, the blue dots stay in their place, but they have to rotate
    /// with the torso"): the body markers are tied to the rider's bones –
    /// at rest exactly where the layout puts them, turned with the rider
    /// about its feet, and on their bones through the idle animation (the
    /// same root, scale and pose `sync_rider` gives the rendered rider),
    /// projected with the frame's camera within a pixel of the bone.
    #[test]
    fn body_markers_follow_the_riders_bones() {
        use ocw_core::character::{Age, BaseBody, BodyShape, Character};
        let layout = ocw_assets::workshop::layout(3);
        let (feet, _) = layout.mirror_rider();
        let model = ocw_assets::shipped::rider_model();
        let bone = |a: &BodyAnchor| model.nodes.get(a.node).map(|n| n.name.clone());
        for c in [
            Character::default(),
            Character {
                height_cm: 158,
                base: BaseBody::B,
                shape: BodyShape::Ample,
                age: Age::Seventies,
                ..Character::default()
            },
            Character {
                height_cm: 199,
                shape: BodyShape::Skinny,
                ..Character::default()
            },
        ] {
            let c = c.validated();
            // The root's scale is the body fit's (as `sync_rider` takes it).
            let rig = ocw_assets::shipped::rider_rig();
            let fit = ocw_assets::pose::BodyFit::new(
                &rig.for_body(&c),
                &ocw_assets::shipped::bike_rig(ProfileId::Road),
                c.scale(),
            );
            assert!((body_scale(&c) - fit.scale).abs() < 1e-6);
            let anchors = body_anchors(&layout, &c);
            // The head's seven buttons, the jersey, the body, the gloves,
            // the shorts, the socks, the shoes.
            for a in &anchors[..7] {
                assert_eq!(bone(a).as_deref(), Some("head"));
            }
            assert_eq!(bone(&anchors[7]).as_deref(), Some("torso"));
            assert!(matches!(
                bone(&anchors[8]).as_deref(),
                Some("pelvis" | "torso")
            ));
            assert!(bone(&anchors[9]).unwrap().starts_with("hand"));
            assert!(
                bone(&anchors[10]).unwrap().starts_with("shin")
                    || bone(&anchors[10]).unwrap().starts_with("thigh")
            );
            assert!(bone(&anchors[11]).unwrap().starts_with("shin"));
            assert!(bone(&anchors[12]).unwrap().starts_with("foot"));
            // At rest: the layout's points.
            let rest = standing_rider_spots(&layout, &c, 0.0, 0.0);
            for (a, b) in rest.iter().zip(layout.rider_hotspots(c.scale())) {
                assert!(a.distance(b) < 1e-4, "{a} {b}");
            }
            // Turned: every point turned about the vertical through the feet.
            for yaw in [0.6f32, -1.3, std::f32::consts::PI] {
                let turned = standing_rider_spots(&layout, &c, yaw, 0.0);
                let q = Quat::from_rotation_y(yaw);
                for (i, (t, r)) in turned.iter().zip(rest).enumerate() {
                    let want = feet + q * (r - feet);
                    assert!(t.distance(want) < 1e-3, "{i} at {yaw}: {t} {want}");
                    // (The head's and the torso's markers sit near the
                    // axis; the others move round it.)
                    let off_axis = Vec2::new(r.x - feet.x, r.z - feet.z).length() > 0.05;
                    if yaw.abs() > 1.0 && off_axis {
                        assert!(t.distance(r) > 0.03, "{i} at {yaw} did not move");
                    }
                }
            }
            // Idling: the points move with their bones and stay on them.
            let rest_nodes = standing_rider_nodes(&layout, &c, 0.0, 0.0);
            let start = standing_rider_spots(&layout, &c, 0.9, 0.0);
            let mut moved = 0.0f32;
            for k in 1..40 {
                let t = k as f32 * 0.37;
                let nodes = standing_rider_nodes(&layout, &c, 0.9, t);
                let spots = standing_rider_spots(&layout, &c, 0.9, t);
                for (i, a) in anchors.iter().enumerate() {
                    let d = spots[i].distance(nodes[a.node].transform_point3(Vec3::ZERO));
                    let d0 = rest[i].distance(rest_nodes[a.node].transform_point3(Vec3::ZERO));
                    assert!((d - d0).abs() < 1e-3, "{i} at {t}: {d} vs {d0}");
                }
                moved = moved.max(spots[9].distance(start[9]));
            }
            assert!(
                moved > 0.005,
                "the hand's marker never moved with the sway: {moved}"
            );
        }
        // Projected with a camera in front of the turned rider: each marker
        // within a pixel of its bone's point (on a 390 x 844 phone).
        let c = Character::default();
        let size = Vec2::new(390.0, 844.0);
        let spots = standing_rider_spots(&layout, &c, 2.2, 5.0);
        let nodes = standing_rider_nodes(&layout, &c, 2.2, 5.0);
        let view = WorkshopView {
            open: true,
            eye: feet + Vec3::new(-2.4, 1.2, 0.3),
            target: feet + Vec3::Y,
            fov_y: 0.8,
            ..Default::default()
        };
        for (i, a) in body_anchors(&layout, &c).iter().enumerate() {
            let m = view_to_window(&view, size, spots[i]).expect("on the window");
            let b = view_to_window(&view, size, anchor_point(a, &nodes)).expect("on the window");
            assert!(m.distance(b) < 1.0, "{i}: {m} {b}");
        }
    }

    /// Regression (2026-11-17, the helmet on the hook read faintly, "inside
    /// out"): every helmet hangs upright, its front towards the room, the
    /// peg inside the shell, the shell against the wall and not in it; the
    /// shell's liner faces inwards, so the open face shows the inside, not
    /// the wall through it.
    #[test]
    fn the_helmet_hangs_on_its_hook_upright_facing_the_room() {
        let model = ocw_assets::shipped::rider_model();
        let skull = ocw_assets::rider::skull_centre();
        for bikes in [1, 6, 24] {
            let layout = ocw_assets::workshop::layout(bikes);
            let hook = layout.helmet_hook();
            let wall = layout.bounds.1.x;
            for h in ocw_assets::helmet::Helmet::ALL {
                let i = model.node(h.node()).expect("helmet node");
                let t = hook_helmet_transform(model, i, hook, wall);
                let up = t.rotation * Vec3::Y;
                let front = t.rotation * Vec3::NEG_Z;
                assert!(up.y > 0.9, "{h:?} upright: {up}");
                assert!(front.x < -0.9, "{h:?} facing the room: {front}");
                let pts: Vec<Vec3> = model.nodes[i]
                    .primitives
                    .iter()
                    .flat_map(|p| &p.positions)
                    .map(|q| t.transform_point(Vec3::from(*q)))
                    .collect();
                let max = pts.iter().fold(Vec3::MIN, |a, b| a.max(*b));
                let min = pts.iter().fold(Vec3::MAX, |a, b| a.min(*b));
                assert!(
                    max.x < wall && max.x > wall - 0.03,
                    "{h:?} against the wall: {max}"
                );
                assert!(min.x > wall - 0.6, "{h:?}");
                // The peg (from the wall to the hook) inside the shell's
                // height and width.
                assert!(min.y < hook.y && hook.y < max.y, "{h:?} on the peg");
                assert!(min.z < hook.z && hook.z < max.z, "{h:?}");
                // The skull's centre (where a head would be) under the peg.
                let head = model.node(ocw_assets::pose::nodes::HEAD).unwrap();
                let c = t.transform_point(skull - Vec3::from(model.world(head).translation));
                assert!((hook.y - c.y - 0.07).abs() < 1e-4);
            }
        }
        // The liner: the shell's triangles turned to face its middle.
        let i = model.node(ocw_assets::helmet::Helmet::Road.node()).unwrap();
        let head = model.node(ocw_assets::pose::nodes::HEAD).unwrap();
        let centre = skull - Vec3::from(model.world(head).translation);
        for p in &model.nodes[i].primitives {
            if model.materials[p.material].name != "helmet" {
                continue;
            }
            let facing = |q: &Primitive| {
                q.indices
                    .chunks(3)
                    .filter(|t| {
                        let [a, b, c] = [0, 1, 2].map(|k| Vec3::from(q.positions[t[k] as usize]));
                        (b - a).cross(c - a).dot((a + b + c) / 3.0 - centre) > 0.0
                    })
                    .count() as f32
                    / (q.indices.len() / 3) as f32
            };
            let liner = inner_lining(p);
            assert!(facing(p) > 0.7, "the shell faces out");
            assert!(facing(&liner) < 0.3, "the liner faces in");
            assert_eq!(liner.indices.len(), p.indices.len());
        }
    }

    /// Six groupset tiles and a long card, as in the picture of the bug.
    fn groupset_tiles(detail: Vec<String>, shown: usize) -> PickerView {
        let names = [
            "Stock road groupset",
            "Endurance 11-speed mechanical groupset",
            "Endurance 12-speed mechanical groupset",
            "Endurance 12-speed electronic groupset",
            "Race 12-speed electronic groupset, upper tier",
            "Race 12-speed electronic groupset",
        ];
        PickerView {
            title: "Groupset – Road - standard".into(),
            subtitle: Some(
                "This bike: ±0.0 % flat · ±0.0 % climb vs stock · 8.00 kg (stock weight)".into(),
            ),
            rows: names
                .iter()
                .map(|n| PickerRowView {
                    left: n.to_string(),
                    right: "Upper · 2,549 ♥".into(),
                    thumb: Some(crate::thumbs::ThumbKey::Part(crate::thumbs::PartThumb {
                        profile: ProfileId::Road,
                        slot: "groupset".into(),
                        model: "stock".into(),
                        paint: Rgb(0x808080),
                    })),
                    gain: "+0.1 % flat · +0.8 % climb".into(),
                    weight: "−1,500 g".into(),
                    ..Default::default()
                })
                .collect(),
            focus: 4,
            detail,
            tiles: Some(TilesView {
                cols: 3,
                first: 0,
                shown,
                rows: 2,
            }),
            ..Default::default()
        }
    }

    /// Regression (2026-11-17, the bike stand's card ran out at the
    /// panel's bottom under two rows of tiles): the panel's estimate
    /// matches the picture of the bug (2560 × 1440: the grid ends about
    /// 65 vh into the panel), and in 16:9, 16:10, 4:3 and 21:9 windows the
    /// card shows only what fits – a part of its lines, in order, never
    /// nothing; a short card and a card under a list are shown whole.
    #[test]
    fn the_stand_card_fits_under_the_tiles() {
        use panel_layout::*;
        let long: Vec<String> = [
            "Benefit: −500 g: +0.8 % at 6 %, +0.1 % flat",
            "Bike: 7.50 kg · +0.1 % flat, +0.8 % at 6 % vs stock",
            "Upper tier · 2,600 g · 2,549 ♥",
            "Against the base part: +0.1 % flat · +0.8 % climb · −500 g",
            "Effect: −500 g · drivetrain +0.6 %",
            "Fitted with: Race crankset · Race 12-speed cassette · Race chain (in the price and weight; the parts they replace go to your spare parts)",
            "Counts in free ride and Open races; cosmetic in Profile / Equal races (the default)",
        ]
        .map(String::from)
        .to_vec();
        let v = groupset_tiles(long.clone(), 6);
        let (used, inner_h, _) = panel_room(&v, 16.0 / 9.0);
        assert!((60.0..72.0).contains(&used), "{used} vh above the card");
        assert!(
            used + 2.0 * CARD_PAD + text_vh(long.len(), CARD_TEXT) > inner_h,
            "it ran out"
        );
        for aspect in [16.0 / 9.0, 16.0 / 10.0, 4.0 / 3.0, 21.0 / 9.0] {
            let shown = fitted_card(&v, aspect);
            assert!(!shown.is_empty(), "{aspect}");
            let mut rest = long.iter();
            assert!(
                shown.iter().all(|l| rest.any(|d| d == l)),
                "{aspect}: {shown:?}"
            );
            let (used, inner_h, inner_w) = panel_room(&v, aspect);
            let w = inner_w - 2.0 * CARD_PAD;
            let card: f32 = shown
                .iter()
                .map(|l| text_vh(wrapped_lines(l, w, CARD_TEXT), CARD_TEXT))
                .sum::<f32>()
                + CARD_GAP * (shown.len() - 1) as f32;
            let total = used + GAP + CARD_MARGIN + 2.0 * CARD_PAD + card;
            assert!(total <= inner_h, "{aspect}: {total} of {inner_h} vh");
        }
        // The benefit comes first and is kept at 16:9.
        assert_eq!(fitted_card(&v, 16.0 / 9.0)[0], long[0]);
        // One row of tiles and a short card: whole.
        let short = vec!["Benefit: +0.1 % flat".to_string(), "Bike: 8.00 kg".into()];
        assert_eq!(
            fitted_card(&groupset_tiles(short.clone(), 3), 16.0 / 9.0),
            short
        );
        // Under a list the card is whole.
        let mut list = groupset_tiles(long.clone(), 6);
        list.tiles = None;
        assert_eq!(fitted_card(&list, 4.0 / 3.0), long);
        // The word wrap of the estimate.
        assert_eq!(wrapped_lines("aaa bbb ccc", 7.0 * 2.0 * 0.6 + 0.01, 2.0), 2);
        assert_eq!(wrapped_lines("", 10.0, 2.0), 1);
        assert_eq!(wrapped_lines("abcdefghij", 4.0 * 0.6 + 0.01, 1.0), 3);
    }

    /// The kit pickers' swatch row (4N Q30 (a)): the thirteen colours in
    /// one row in every window from 4:3 to 21:9, each at most
    /// `SWATCH_MAX`; a narrow panel wraps them at the smallest size; the
    /// panel's estimate counts the row, and the card still fits under
    /// two rows of rider tiles.
    #[test]
    fn the_swatch_row_fits_above_the_tiles() {
        use panel_layout::*;
        for aspect in [4.0 / 3.0, 16.0 / 10.0, 16.0 / 9.0, 21.0 / 9.0] {
            let inner_w = WIDTH_VW * aspect - 2.0 * (PAD_X + BORDER);
            let (size, rows) = swatch_layout(13, inner_w);
            assert_eq!(rows, 1, "{aspect}");
            assert!(
                (SWATCH_MIN..=SWATCH_MAX).contains(&size),
                "{aspect}: {size}"
            );
            assert!(
                13.0 * size + 12.0 * SWATCH_GAP <= inner_w + 1e-3,
                "{aspect}"
            );
        }
        // A phone held upright: rows of the smallest swatches.
        let (size, rows) = swatch_layout(13, 30.0);
        assert_eq!(size, SWATCH_MIN);
        assert!(rows > 1);
        let per_row = 13usize.div_ceil(rows);
        assert!(per_row as f32 * SWATCH_MIN + (per_row - 1) as f32 * SWATCH_GAP <= 30.0);
        assert_eq!(swatch_layout(0, 30.0), (0.0, 0));
        // The estimate: the row adds its label and its swatches.
        // Two rows of square rider tiles, as the gloves' picker shows them.
        let mut v = PickerView {
            title: "Gloves – your kit".into(),
            rows: (0..7)
                .map(|i| PickerRowView {
                    left: format!("Race gloves {i}"),
                    right: "1,240 ♥".into(),
                    swatch: Some(Rgb(0x1E1E22)),
                    ..Default::default()
                })
                .collect(),
            detail: vec!["Free – looks only".into()],
            tiles: Some(TilesView {
                cols: 3,
                first: 0,
                shown: 6,
                rows: 2,
            }),
            ..Default::default()
        };
        let (before, _, _) = panel_room(&v, 16.0 / 9.0);
        v.swatches = Some(SwatchRowView {
            label: "Colour of the gloves: standard (black)".into(),
            colours: vec![Rgb(0x1E1E22); 13],
            selected: 0,
            focused: true,
            standard: Some(0),
            chosen: 0,
        });
        let (after, inner_h, inner_w) = panel_room(&v, 16.0 / 9.0);
        let (size, _) = swatch_layout(13, inner_w);
        let label = text_vh(1, SWATCH_LABEL);
        assert!((after - before - (2.0 * GAP + label + size)).abs() < 1e-3);
        assert!(after < inner_h, "{after} of {inner_h}");
        assert_eq!(
            fitted_card(&v, 16.0 / 9.0),
            vec!["Free – looks only".to_string()]
        );
    }

    #[test]
    fn bikes_move_between_hook_and_stand_in_an_arc() {
        let layout = ocw_assets::workshop::layout(6);
        let models = BikeModels::default();
        let bike = models.get(ProfileId::Road, &[]);
        let stand = layout.stand_bike;
        assert_eq!(bike_pose(&layout, 0, 0, None, &bike), stand);
        let hook = layout.hooks[2].bike_pose(bike.wheel_radius, bike.wheelbase);
        assert_eq!(bike_pose(&layout, 2, 0, None, &bike), hook);
        // Mid-swap both are lifted above the straight line.
        let mid = bike_pose(&layout, 2, 0, Some((0, 2, 0.5)), &bike);
        assert!(mid.0.y > (hook.0.y + stand.0.y) / 2.0 + 0.2);
        let end = bike_pose(&layout, 2, 0, Some((0, 2, 1.0)), &bike);
        assert!(end.0.distance(stand.0) < 1e-4);
        let back = bike_pose(&layout, 0, 0, Some((0, 2, 1.0)), &bike);
        let own_hook = layout.hooks[0].bike_pose(bike.wheel_radius, bike.wheelbase);
        assert!(back.0.distance(own_hook.0) < 1e-4);
    }

    /// The planar reflection (spec 4C): what the mirror camera sees of a
    /// room point at a picture position is what the eye sees of the point
    /// mirrored at the glass, at the glass point mapped to the same
    /// position; the near plane lies on the glass; the sub view is the
    /// glass rectangle.
    #[test]
    fn the_mirror_camera_is_the_reflection_of_the_eye() {
        let layout = ocw_assets::workshop::layout(6);
        let (glass, half) = layout.mirror_glass();
        let eye = layout.dress_view(false).eye;
        let m = mirror_cam(eye, glass, half).expect("in front of the mirror");
        assert!((m.eye.x - glass.x - (glass.x - eye.x)).abs() < 1e-5);
        assert_eq!((m.eye.y, m.eye.z), (eye.y, eye.z));
        assert!((m.near - (glass.x - eye.x)).abs() < 0.01);
        assert_eq!(m.sub.size, UVec2::new(860, 1760));
        let full = m.sub.full_size.as_vec2();
        // A room point (the rider's head) and where each camera sees it.
        let q = layout.rider_hotspots(1.0)[0];
        // The mirror camera: through the plane, then into the sub view.
        let t = (glass.x - m.eye.x) / (q.x - m.eye.x);
        let hit = m.eye + (q - m.eye) * t;
        let d = glass.x - eye.x;
        let hh = (m.fov * 0.5).tan() * d;
        let hw = hh * full.x / full.y;
        let px = Vec2::new(eye.z - hit.z + hw, eye.y + hh - hit.y) * MIRROR_GRID;
        let uv_cam = (px - m.sub.offset) / m.sub.size.as_vec2();
        // The eye: the mirrored point, through the glass.
        let q2 = Vec3::new(2.0 * glass.x - q.x, q.y, q.z);
        let t = (glass.x - eye.x) / (q2.x - eye.x);
        let seen = eye + (q2 - eye) * t;
        let uv_glass = mirror_uv(glass, half, seen);
        assert!(uv_cam.distance(uv_glass) < 2e-3, "{uv_cam} vs {uv_glass}");
        assert!((0.0..=1.0).contains(&uv_glass.x) && (0.0..=1.0).contains(&uv_glass.y));
        // The glass corners map to the picture's corners.
        let top_left = mirror_uv(glass, half, glass + Vec3::new(0.0, half.y, half.x));
        assert!(top_left.distance(Vec2::ZERO) < 1e-5, "{top_left}");
        let bottom_right = mirror_uv(glass, half, glass + Vec3::new(0.0, -half.y, -half.x));
        assert!(bottom_right.distance(Vec2::ONE) < 1e-5, "{bottom_right}");
        // Behind the glass: no mirror camera.
        assert!(mirror_cam(glass + Vec3::X, glass, half).is_none());
    }

    /// *Try on the bike* (spec 4C): on the stand bike as built (with its
    /// parts), riders of every height sit on the saddle at their height and
    /// pedal at the slow try-on cadence with the feet on the pedals.
    #[test]
    fn the_try_on_pose_keeps_the_feet_on_the_pedals() {
        use ocw_assets::pose::{BikeRig, BodyFit, PoseParams, nodes, pose};
        let models = BikeModels::default();
        let rig = ocw_assets::shipped::rider_rig();
        let model = ocw_assets::shipped::rider_model();
        for (profile, variants) in [
            (ProfileId::Road, vec!["wheel-carbon-50".to_string()]),
            (ProfileId::TimeTrial, vec![]),
            (ProfileId::Mountain, vec![]),
        ] {
            let built = models.get(profile, &variants);
            let bike = BikeRig::from_model(&built.model).unwrap();
            for cm in [158.0f32, 178.0, 196.0] {
                let body = BodyFit::new(&rig, &bike, cm / 178.0);
                let mut crank = 0.0;
                for _ in 0..12 {
                    crank = ocw_assets::anim::advance_crank(crank, TRY_ON_RPM, 0.1);
                    let p = pose(
                        &body.rider,
                        &body.bike,
                        &body.fit,
                        &PoseParams {
                            crank,
                            ..Default::default()
                        },
                    );
                    let mut posed = model.clone();
                    p.apply(&mut posed);
                    let pi = posed.node(nodes::PELVIS).unwrap();
                    posed.nodes[pi].translation = p.pelvis.0 / body.scale;
                    for side in 0..2 {
                        let cleat = posed.position(nodes::CLEAT[side]).unwrap() * body.scale;
                        assert!(
                            cleat.distance(body.bike.pedal(side, crank)) < 0.03,
                            "{profile:?} {cm} cm"
                        );
                    }
                }
                // 45 rpm for 1.2 s: 0.9 of a turn.
                assert!(
                    (crank - 0.9 * std::f32::consts::TAU).abs() < 1e-3,
                    "{crank}"
                );
            }
        }
    }

    #[test]
    fn built_bikes_have_their_hotspots_and_are_cached() {
        let models = BikeModels::default();
        let a = models.get(ProfileId::Gravel, &["tyre-gravel-40".into()]);
        let b = models.get(
            ProfileId::Gravel,
            &["tyre-gravel-40".into(), "tyre-gravel-40".into()],
        );
        assert!(Arc::ptr_eq(&a, &b), "one build per key");
        assert_eq!(a.anchors.len(), ocw_assets::bikes::HOTSPOT_SLOTS.len());
        let (lo, hi) = a.bounds;
        for (_, p) in &a.anchors {
            assert!(
                p.cmpge(lo - Vec3::splat(0.2)).all() && p.cmple(hi + Vec3::splat(0.2)).all(),
                "{p}"
            );
        }
        let c = bike_corners((Vec3::X, Quat::IDENTITY), &a);
        assert!((c[0] - (lo + Vec3::X)).length() < 1e-5);
    }

    /// The jersey designer's rows as its app writes them.
    fn designer_list(focus: usize, keypad: bool) -> PickerView {
        PickerView {
            title: "Jersey designer – your kit".into(),
            rows: [
                "Pattern",
                "Cut",
                "First colour",
                "Second colour",
                "Third colour",
                "Race number",
                "Pattern on the helmet",
            ]
            .iter()
            .enumerate()
            .map(|(i, n)| PickerRowView {
                group: (i == 0).then(|| "Free design".into()),
                left: n.to_string(),
                right: "none".into(),
                stepped: true,
                ..Default::default()
            })
            .collect(),
            focus,
            detail: vec!["Race number: none".into(), "On your back.".into()],
            steps: true,
            keypad,
            kept_line: Some(HINT.into()),
            ..Default::default()
        }
    }

    const HINT: &str = "Preview – press A / Enter / click to choose";

    /// The panel drawn by the real [`draw_ui`] and laid out with the real
    /// font in a window of `size` px, the UI scaled by `k`.
    fn panel_app(size: Vec2, k: f32) -> App {
        let physical = size.as_uvec2();
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            bevy::asset::AssetPlugin::default(),
            bevy::window::WindowPlugin {
                primary_window: Some(Window {
                    resolution: bevy::window::WindowResolution::new(physical.x, physical.y)
                        .with_scale_factor_override(1.0),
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
            WorkshopCorePlugin,
        ))
        .init_asset::<TextureAtlasLayout>()
        .init_resource::<Scene>()
        .init_resource::<crate::thumbs::Thumbnails>()
        .insert_resource(UiScale(k))
        .add_systems(Startup, move |mut c: Commands, mut scene: ResMut<Scene>| {
            // What the renderer would work out from the window.
            let mut camera = Camera::default();
            camera.computed.target_info = Some(bevy::camera::RenderTargetInfo {
                physical_size: physical,
                scale_factor: 1.0,
            });
            scene.camera = Some(c.spawn((Camera2d, camera, GlobalTransform::default())).id());
            scene.ui = Some(spawn_ui(&mut c, Handle::default()));
        })
        .add_systems(Update, draw_ui);
        app.finish();
        app
    }

    /// The panel's targets as laid out for `p` (window px).
    fn laid_out(
        app: &mut App,
        p: &PickerView,
        caption: Option<&str>,
    ) -> std::collections::BTreeMap<String, Rect> {
        {
            let mut v = app.world_mut().resource_mut::<WorkshopView>();
            v.open = true;
            v.picker = Some(p.clone());
            v.caption = caption.map(Into::into);
        }
        for _ in 0..4 {
            app.update();
        }
        let mut q = app
            .world_mut()
            .query::<(&TapTarget, &ComputedNode, &UiGlobalTransform)>();
        q.iter(app.world())
            .filter(|(t, n, _)| {
                n.size().x > 0.5
                    && ["row:", "step:", "choose:", "key:", "more:"]
                        .iter()
                        .any(|k| t.0.starts_with(k))
            })
            .map(|(t, n, g)| (t.0.clone(), Rect::from_center_size(g.translation, n.size())))
            .collect()
    }

    /// The target a press at `at` hits: the smallest one there.
    fn hit(t: &std::collections::BTreeMap<String, Rect>, at: Vec2) -> &str {
        t.iter()
            .filter(|(_, r)| r.contains(at))
            .min_by(|a, b| {
                a.1.size()
                    .element_product()
                    .total_cmp(&b.1.size().element_product())
            })
            .map_or("nothing", |(n, _)| n)
    }

    /// Row `i` of the designer showing `value`, a preview of it.
    fn previewed(mut p: PickerView, i: usize, value: &str) -> PickerView {
        p.focus = i;
        p.rows[i].right = format!("{value}  (preview)");
        p.rows[i].previewed = true;
        p.subtitle = Some(HINT.into());
        p
    }

    /// Two presses on one spot are two presses of one button: the preview's
    /// √ and hint, a value that wraps, the scene's note and the rows a phone
    /// has room for move nothing under the pointer. (The first version of
    /// ‹ › put the √ where › had been: the second click on › chose the
    /// value; the hint pushed the on-screen keys down between 7 and 7.)
    #[test]
    fn a_second_press_on_the_same_spot_hits_the_same_button() {
        for (size, k) in [
            (Vec2::new(1280.0, 800.0), 1.0),
            (Vec2::new(1920.0, 1080.0), 1.0),
            (Vec2::new(2560.0, 1440.0), 1.0),
            (Vec2::new(390.0, 844.0), 0.75),
            (Vec2::new(375.0, 667.0), 0.75),
            (Vec2::new(844.0, 390.0), 0.75),
        ] {
            let note = Some("Race number 42 – on your back and both hips, seen by everyone.");
            for i in 0..7 {
                let mut app = panel_app(size, k);
                // Shown as it opens; a row further down after *Down* (its
                // page's last row in focus).
                let mut open = designer_list(0, false);
                let mut before = laid_out(&mut app, &open, None);
                while !before.contains_key(&format!("row:{i}")) {
                    assert!(before.contains_key("more:down"), "{size} {i}: {before:?}");
                    let shown: Vec<usize> = (0..7)
                        .filter(|r| before.contains_key(&format!("row:{r}")))
                        .collect();
                    open.focus = (shown[shown.len() - 1] + 1 + shown.len()).min(7) - 1;
                    before = laid_out(&mut app, &open, None);
                }
                for dir in ["-", "+"] {
                    let name = format!("step:{i}:{dir}");
                    let at = before
                        .get(&name)
                        .unwrap_or_else(|| panic!("{size}: {name} in {before:?}"))
                        .center();
                    for value in ["43", "a sash across the chest, second colour"] {
                        let after = laid_out(&mut app, &previewed(open.clone(), i, value), None);
                        assert_eq!(
                            hit(&after, at),
                            name,
                            "{size} {value}: {at} {after:?} before {before:?}"
                        );
                        assert_eq!(before[&name], after[&name], "{size} {name}");
                        assert!(after.contains_key(&format!("choose:{i}")));
                    }
                    // Chosen: the note comes, the button stays.
                    let mut saved = open.clone();
                    saved.focus = i;
                    let after = laid_out(&mut app, &saved, note);
                    assert_eq!(before[&name], after[&name], "{size} {name} with the note");
                }
            }
            // The on-screen keys, none typed yet and after the first digit.
            let mut app = panel_app(size, k);
            let keys = designer_list(5, true);
            let before = laid_out(&mut app, &keys, None);
            assert_eq!(before.keys().filter(|n| n.starts_with("key:")).count(), 13);
            for (p, note) in [(previewed(keys.clone(), 5, "7"), None), (keys, note)] {
                let after = laid_out(&mut app, &p, note);
                for (name, r) in before.iter().filter(|(n, _)| n.starts_with("key:")) {
                    assert_eq!(hit(&after, r.center()), name, "{size}");
                    assert_eq!(*r, after[name], "{size} {name}");
                }
            }
        }
    }

    /// The designer's list fits its panel (bug 2026-12-24: on a phone
    /// the last rows ran out of the panel): what does not fit
    /// is reached with *Up* / *Down*, the focused row always shown.
    #[test]
    fn the_designers_rows_fit_the_panel_on_phones() {
        let desk = list_room(&designer_list(0, false), Vec2::new(1280.0, 720.0), 0);
        assert_eq!(desk.rows, 0..7);
        for size in [
            Vec2::new(390.0, 844.0),
            Vec2::new(375.0, 667.0),
            Vec2::new(844.0, 390.0),
        ] {
            for focus in 0..7 {
                let l = list_room(&designer_list(focus, false), size, 0);
                assert!(l.rows.contains(&focus), "{size:?} {focus}: {:?}", l.rows);
                // A press on a row that is shown does not scroll the list.
                for f in l.rows.clone() {
                    let again = list_room(&designer_list(f, false), size, l.rows.start);
                    assert_eq!(again.rows, l.rows, "{size:?} {f}");
                }
                assert!((2..7).contains(&l.rows.len()), "{size:?}: {:?}", l.rows);
            }
            // The keys take the other rows' place.
            assert_eq!(list_room(&designer_list(5, true), size, 0).rows, 5..6);
        }
    }

    /// The panel's real observers: a finger on a row does not hover it (the
    /// preview rebuilt the panel under the finger and its lift was no click
    /// any more), its tap presses it; ‹ ›, √ and the keys push their own
    /// event only, not their row's too.
    #[test]
    fn a_tap_presses_the_designers_buttons_and_never_hovers() {
        use bevy::picking::events::Pointer;
        use bevy::picking::pointer::{Location, PointerId};
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .init_resource::<WorkshopPointer>();
        // Pointer events only bubble in a world that knows windows.
        app.world_mut().register_component::<Window>();
        app.add_systems(Startup, |mut commands: Commands| {
            let size = Vec2::new(390.0, 844.0);
            commands.spawn(Node::default()).with_children(|c| {
                let r = PickerRowView {
                    left: "Race number".into(),
                    right: "42  (preview)".into(),
                    previewed: true,
                    stepped: true,
                    ..Default::default()
                };
                let mut row = c.spawn_empty();
                spawn_stepped_row(&mut row, 5, &r, true, size, false);
                observe_list_row(&mut row, 5);
                spawn_number_keys(c, size);
                spawn_more_rows(c, &(2..6), 7, size);
            });
        });
        app.update();
        let target = |app: &mut App, name: &str| {
            let mut q = app.world_mut().query::<(Entity, &TapTarget)>();
            q.iter(app.world())
                .find(|(_, t)| t.0 == name)
                .unwrap_or_else(|| panic!("{name}"))
                .0
        };
        let location = || Location {
            target: bevy::camera::NormalizedRenderTarget::None {
                width: 390,
                height: 844,
            },
            position: Vec2::ZERO,
        };
        let hit = || bevy::picking::backend::HitData::new(Entity::PLACEHOLDER, 0.0, None, None);
        let press = |app: &mut App, name: &str, id: PointerId| {
            let entity = target(app, name);
            let pointer = Pointer::new(id, location());
            app.world_mut().trigger(PointerOver {
                entity,
                pointer: pointer.clone(),
                hit: hit(),
            });
            app.world_mut().trigger(PointerClick {
                entity,
                pointer: pointer.clone(),
                button: PointerButton::Primary,
                hit: hit(),
                duration: std::time::Duration::from_millis(100),
                count: 1,
            });
            app.world_mut().trigger(PointerOut {
                entity,
                pointer,
                hit: hit(),
            });
            app.world_mut().flush();
            std::mem::take(&mut app.world_mut().resource_mut::<WorkshopPointer>().0)
        };
        use WorkshopPointerEvent as E;
        let finger = PointerId::Touch(3);
        for (name, e) in [
            ("row:5", E::RowClick(5)),
            ("choose:5", E::RowClick(5)),
            ("step:5:-", E::RowStep(5, -1)),
            ("step:5:+", E::RowStep(5, 1)),
            ("key:4", E::Key(NumberKey::Digit(4))),
            ("key:none", E::Key(NumberKey::None)),
            ("key:del", E::Key(NumberKey::Erase)),
            ("key:ok", E::Key(NumberKey::Ok)),
            ("more:up", E::RowShow(0)),
            ("more:down", E::RowShow(6)),
        ] {
            assert_eq!(press(&mut app, name, finger), vec![e], "{name}");
        }
        // The mouse hovers as before.
        assert_eq!(
            press(&mut app, "step:5:+", PointerId::Mouse),
            vec![E::Row(5), E::RowStep(5, 1), E::RowLeave]
        );
    }
}
