//! The workshop scene as a Bevy-free model (spec §14 Phase 4, 4A, 4B):
//! the bikes on the stand and the wall, the zones, the camera states, the
//! swap, the hotspots and the part picker. Input arrives as abstract
//! [`Act`]s; what the app has to do comes back as [`Out`]: console
//! command lines (the menu's rule, §3.2.1: menu, console and scripts
//! share one code path) and leaving.
//!
//! Navigation: in the room ← / → cycle the bikes (the stand's first,
//! then the hooks left to right, wrapping), ↑ / ↓ step through the zones
//! wall – stand – bench – mirror; Confirm on a wall bike swaps it onto
//! the stand ([`SWAP_S`]), on the stand bike goes to the stand view with
//! the part hotspots; there the directions move between the hotspots in
//! screen space, LB / RB step through the slots, Confirm opens the
//! picker. Back goes one level up and leaves from the overview; leaving
//! applies the changes ([`Out::Leave`]) – never before (4L Q1).
//!
//! The changing corner (W4, spec 4C): Confirm at the mirror opens the
//! character editor ([`View::Dress`]): the rider stands in front of the
//! mirror; the directions move between the rider's hotspots (head,
//! torso, hands, legs, feet) in screen space, LB / RB step through the
//! slots ([`MirrorSlot::ALL`]: kit and free character slots), Confirm
//! opens the slot's picker (free choices apply at once as a `character`
//! line; kit is bought / worn / sold like parts) or, on *Try on the
//! bike*, puts the rider on the stand bike ([`View::TryOn`]); Back steps
//! out again. The jersey designer's pages (spec §14 Phase 8 T6) are slots
//! too: ↑ / ↓ pick a field, ← / → change it on a draft shown live,
//! Confirm applies the design (a `kit.design` line).

use bevy::math::{Vec2, Vec3};
use ocw_assets::parts::{Catalogue, Slot};
use ocw_assets::workshop::Layout;
use ocw_core::Rgb;

use super::bench::{self, BenchPage};
use super::camera::{self, CameraMachine, Orbit, Pose, Poses, View};
use super::input::Act;
use super::nav::{self, Dir, Rect};
use super::picker::{self, Kind, MirrorSlot, Picker, Region, Section};
use super::wallet::{Bike, Garage};

/// Length of the bike swap (s): the stand's bike back onto its hook, the
/// chosen one down onto the stand.
pub const SWAP_S: f32 = 1.2;

/// A swap under way.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Swap {
    /// The bike going back to its hook, and the one coming to the stand.
    pub from: usize,
    pub to: usize,
    pub t: f32,
}

impl Swap {
    pub fn progress(&self) -> f32 {
        (self.t / SWAP_S).clamp(0.0, 1.0)
    }
}

/// Where the picker's panel starts (a share of the window's width; the
/// renderer's panel is 40 vw wide, 1.5 vw from the right).
pub const PANEL_LEFT: f32 = 0.58;

/// What the app does after an update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Out {
    /// Run this console command line.
    Line(String),
    /// Leave the workshop; `apply`: the bike changed (send `BikeChange`);
    /// `then`: a line to run afterwards (the menu page of the mirror).
    Leave { apply: bool, then: Option<String> },
    /// Back to the start room's list (spec 3.2.8).
    ToList,
}

/// The zones of the room (spec §14 Phase 4, 4A).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zone {
    Wall,
    Stand,
    Bench,
    Mirror,
}

/// What the model needs to know about the world this frame.
pub struct Ctx<'a> {
    pub cat: &'a Catalogue,
    pub garage: &'a Garage,
    pub balance: i64,
    /// A purchase, sale or repair is on its way to the account.
    pub waiting: bool,
    pub layout: &'a Layout,
    /// Window size (logical px).
    pub size: Vec2,
    /// The hotspot anchors of the stand bike (world), per slot.
    pub anchors: &'a [(Slot, Vec3)],
    /// The corners of each bike's box (world), by bike index (on its hook
    /// or on the stand, wherever it is).
    pub boxes: &'a [[Vec3; 8]],
    /// The rider's character now (spec 4C).
    pub character: ocw_core::Character,
    /// The rider's whole look now (the designer's start, Phase 8 T6).
    pub look: ocw_core::RiderLook,
    /// The standing rider's hotspots (world; [`Region::ALL`] order).
    pub rider_spots: &'a [Vec3],
}

/// The dressing room's state (spec 4C, W4; the tabs since v7.96).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Dress {
    /// The tab: an index into [`Section::ALL`].
    pub section: usize,
    /// The slot: an index into the tab's [`Section::slots`].
    pub slot: usize,
    /// The focused hotspot ([`Region::ALL`]).
    pub hotspot: usize,
    /// The rider turned about the vertical (orbit, rad).
    pub yaw: f32,
}

impl Default for Dress {
    /// The torso's tab on the jersey (what most riders change first).
    fn default() -> Self {
        let mut d = Self {
            section: 0,
            slot: 0,
            hotspot: 0,
            yaw: 0.0,
        };
        d.focus(
            Region::ALL
                .iter()
                .position(|r| *r == Region::Torso)
                .unwrap_or(0),
        );
        d
    }
}

impl Dress {
    pub fn section(&self) -> Section {
        Section::ALL[self.section % Section::ALL.len()]
    }

    pub fn slot(&self) -> MirrorSlot {
        let s = self.section().slots();
        s[self.slot % s.len()]
    }

    /// The hotspot follows the slot's button (else the tab's first).
    fn follow(&mut self) {
        if let Some(r) = self.slot().region().or_else(|| self.section().region()) {
            self.hotspot = Region::ALL.iter().position(|x| *x == r).unwrap_or(0);
        }
    }

    /// LB / RB, Q / E: the next slot of the tab, then on into the next
    /// tab (the hotspot follows).
    pub fn step(&mut self, d: isize) {
        let n = self.section().slots().len() as isize;
        let at = self.slot as isize + d;
        if (0..n).contains(&at) {
            self.slot = at as usize;
        } else {
            let tabs = Section::ALL.len() as isize;
            self.section = (self.section as isize + d.signum()).rem_euclid(tabs) as usize;
            self.slot = if d < 0 {
                self.section().slots().len() - 1
            } else {
                0
            };
        }
        self.follow();
    }

    /// Tab `i` (a click on it, Tab / Shift+Tab, LT / RT): its first slot.
    pub fn select_section(&mut self, i: usize) {
        self.section = i.min(Section::ALL.len() - 1);
        self.slot = 0;
        self.follow();
    }

    /// The next / previous tab.
    pub fn step_section(&mut self, d: isize) {
        let n = Section::ALL.len() as isize;
        self.select_section((self.section as isize + d).rem_euclid(n) as usize);
    }

    /// Slot `i` of the current tab.
    pub fn select_slot(&mut self, i: usize) {
        self.slot = i.min(self.section().slots().len() - 1);
        self.follow();
    }

    /// Straight to `slot` (in tab `section`, else in its region's tab).
    pub fn set(&mut self, section: Option<Section>, slot: MirrorSlot) -> bool {
        let tab = section.or_else(|| slot.region().map(Section::of_region));
        let Some(tab) = tab else {
            if slot == MirrorSlot::TryOn {
                self.select_section(Section::ALL.len() - 1);
                return true;
            }
            return false;
        };
        let Some(i) = tab.slots().iter().position(|s| *s == slot) else {
            return false;
        };
        self.section = Section::ALL.iter().position(|s| *s == tab).unwrap_or(0);
        self.slot = i;
        self.follow();
        true
    }

    /// A hotspot focused (a click on that part of the body): its region's
    /// tab, on the button's own category.
    pub fn focus(&mut self, i: usize) {
        self.hotspot = i.min(Region::ALL.len() - 1);
        let r = Region::ALL[self.hotspot];
        let tab = Section::of_region(r);
        self.section = Section::ALL.iter().position(|s| *s == tab).unwrap_or(0);
        self.slot = tab.slots().iter().position(|s| *s == r.slot()).unwrap_or(0);
    }
}

/// Markers moved apart as the renderer draws them
/// ([`ocw_render::workshop::spread_markers`] of the points on the window;
/// the ones off it are not drawn and stay where they are).
pub fn spread_on_window(points: Vec<Option<Vec2>>, size: Vec2) -> Vec<Option<Vec2>> {
    let on: Vec<Option<Vec2>> = points
        .iter()
        .map(|p| p.filter(|a| a.x >= 0.0 && a.y >= 0.0 && a.x <= size.x && a.y <= size.y))
        .collect();
    let spread = ocw_render::workshop::spread_markers(&on);
    points
        .into_iter()
        .zip(spread)
        .map(|(p, s)| s.or(p))
        .collect()
}

/// The workshop scene.
#[derive(Debug, Clone, PartialEq)]
pub struct Workshop {
    /// Garage bike ids in hook order (hook i holds bike i).
    pub bikes: Vec<String>,
    pub stand: usize,
    pub focus: usize,
    /// The "+" hook is focused (pointer only).
    pub plus: bool,
    pub zone: Zone,
    pub swap: Option<Swap>,
    pub hotspot: usize,
    pub picker: Option<Picker>,
    /// A short text for the bench / mirror / "+" (or after an action).
    pub caption: Option<String>,
    pub cam: CameraMachine,
    pub orbit: Orbit,
    /// Something changed that leaving applies.
    pub changed: bool,
    /// The character editor (spec 4C).
    pub dress: Dress,
    /// The mirror shows no reflection (low graphics quality,
    /// `workshop.mirror off`): the editor looks straight at the rider.
    pub front_view: bool,
    /// The rider's height against the default (the face close-up's head).
    pub rider_scale: f32,
    /// The page has the way back (the browser's `?open=` from the account
    /// page, 9.2.1 P6): the scene shows no ‹ Back of its own, Back never
    /// leaves the workshop (there is no ride behind it), and a tap beside
    /// everything – not on a marker, a bike, the body or the panel – goes
    /// back one step (the user, 2026-12-01: "there is a double back
    /// button, remove the black one").
    pub page_back: bool,
    /// The scene is the start room (spec 3.2.8): Back from the overview (and
    /// from the wall) leads to its list ([`Out::ToList`]).
    pub room: bool,
    /// The zoom of the views without the stand's orbit – the room, the
    /// bench, the mirror, the dressing room, a part's close-up: the eye's
    /// distance to what it looks at × this ([`ROOM_ZOOM`]; a pinch, the
    /// wheel, + / −; back to 1 with another view or Reset; the user,
    /// 2026-12-01: "touch gestures: implement pinch and zoom").
    pub room_zoom: f32,
    /// The free turn of the room views (yaw, pitch; rad) around what they
    /// look at – a drag, the right stick, Shift + arrows (the user,
    /// 2026-12-01: "with touch gestures we can swirl around the camera");
    /// back to 0 with another view. The eye stays inside the room.
    pub room_turn: Vec2,
    /// The photo wall's photos (their centres, best first; 4P W-P5) and
    /// the one with the focus.
    pub photos: Vec<Vec3>,
    pub photo_sel: usize,
    /// The station just reached: its name shows for [`LABEL_S`] once the
    /// camera stops (seconds shown so far).
    pub arrived: Option<(&'static str, f32)>,
    /// The window's shape (width / height; the close-ups frame for it).
    pub aspect: f32,
    /// The room's item with the focus (the arrows, the left stick and the
    /// D-pad move it to the nearest item that way, hover takes it, Enter /
    /// A selects it; the user, 2026-12-01: "allow selecting items
    /// (mouseclick, selecting the focused items by navigating with cursor
    /// keys or left gamepad stick)"). `None`: the one nearest the middle
    /// once the camera stops.
    pub room_sel: Option<RoomItem>,
    /// A picker just opened by a selection while the camera flies to its
    /// item: it shows in the flight's last third (not while stepping
    /// through an open picker's items).
    pub landing: bool,
    /// The dressing room's "‹ Workshop" has the focus of the keys and the
    /// pad (the arrows reach it from the body's markers; Enter / Ⓐ flies
    /// to the room; spec 4C *Back to the workshop*).
    pub to_workshop_focus: bool,
    /// The stand's and the room's "Dressing room ›" has the focus of the
    /// keys and the pad (the rightmost item of the arrows' ring; Enter /
    /// Ⓐ flies to the dressing room; spec 4C *To the dressing room*).
    pub to_dressing_focus: bool,
    /// The garage door's "Go Ride! 🚴🏻" has the focus of the keys and the
    /// pad (the topmost item of the arrows' ring; Enter / Ⓐ leaves the
    /// workshop and rides; spec 4C *Go Ride*).
    pub go_ride_focus: bool,
}

/// The garage door's button (the user, 2026-12-05: 'Add a new button on
/// the garage door "Go Ride! 🚴🏻"'; spec 4C *Go Ride*).
pub const GO_RIDE: &str = ocw_render::workshop::GO_RIDE;

/// The console line run after "Go Ride!" left the workshop: the menu stays
/// closed – the ride, not the menu the workshop was opened from.
pub const GO_RIDE_THEN: &str = "menu close";

/// Where the garage door's "Go Ride! 🚴🏻" sign is on the window (logical
/// px, its middle): on the room's roller-shutter door in the 3D scene
/// (`ocw_render::workshop::go_ride_sign`) where the door is in the
/// picture (the user, 2026-12-07: 'I want the ride button to be on the
/// exit door of the workshop room' – it shared the top left corner with
/// the account page's "back" button before). The door is in the front
/// wall, behind most of the room's views: there the sign hangs at the
/// window's left edge ([`ocw_render::workshop::go_ride_dock`]), never in
/// the top left corner.
pub fn go_ride_point(pose: &camera::Pose, layout: &Layout, size: Vec2) -> Vec2 {
    door_point(pose, layout, size).unwrap_or_else(|| ocw_render::workshop::go_ride_dock(size))
}

/// The door's sign on the window, if the door is in the picture.
pub fn door_point(pose: &camera::Pose, layout: &Layout, size: Vec2) -> Option<Vec2> {
    let p = ocw_render::workshop::go_ride_sign(layout);
    pose.to_screen(size, p)
        .filter(|a| a.x >= 0.0 && a.y >= 0.0 && a.x <= size.x && a.y <= size.y)
}

/// Whether `at` (logical px) is on the "Go Ride! 🚴🏻" sign (a tap the
/// sign's own click missed, as for "Dressing room ›").
pub fn go_ride_hit(pose: &camera::Pose, layout: &Layout, size: Vec2, at: Vec2) -> bool {
    let p = go_ride_point(pose, layout, size);
    (at.x - p.x).abs() <= 110.0 && (at.y - p.y).abs() <= 28.0
}

/// Where the dressing room's "‹ Workshop" is on the window (logical px):
/// at the left edge, vertically centred (for the arrows' nearest-item
/// steps; drawn by `ocw_render::workshop`).
pub fn to_workshop_point(size: Vec2) -> Vec2 {
    Vec2::new(60.0_f32.min(size.x * 0.15), size.y * 0.5)
}

/// Where the stand's and the room's "Dressing room ›" is on the window
/// (logical px): at the right edge, vertically centred (the mirror image
/// of [`to_workshop_point`]).
pub fn to_dressing_point(size: Vec2) -> Vec2 {
    Vec2::new(size.x - 60.0_f32.min(size.x * 0.15), size.y * 0.5)
}

/// Whether `at` (logical px) is on "Dressing room ›": the right edge's
/// last 150 px, within 32 px of the middle's height (the button is 64 UI
/// px tall – 48 on a phone – and about 150 – 200 px wide).
pub fn to_dressing_hit(size: Vec2, at: Vec2) -> bool {
    at.x >= size.x - 150.0_f32.min(size.x * 0.4) && (at.y - size.y * 0.5).abs() <= 32.0
}

/// The arrows' next item with a button at the window's `edge`: the
/// nearest one that way, else – nothing further that way – the button
/// (the edge's item of the ring, reached from any item).
fn edge_next(
    points: &[Option<Vec2>],
    from: usize,
    dir: Dir,
    button: Option<usize>,
    edge: Dir,
) -> Option<usize> {
    nav::next_in_direction(points, from, dir)
        .or_else(|| button.filter(|b| dir == edge && *b != from))
}

/// [`edge_next`] with the two buttons of the stand and the room:
/// "Dressing room ›" at the right edge and the garage door's "Go Ride!" at
/// the top.
fn edges_next(
    points: &[Option<Vec2>],
    from: usize,
    dir: Dir,
    dressing: Option<usize>,
    ride: Option<usize>,
) -> Option<usize> {
    edge_next(points, from, dir, dressing, Dir::Right)
        .or_else(|| ride.filter(|b| dir == Dir::Up && *b != from))
}

/// A selectable thing of the room's views.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoomItem {
    /// Bike `i` (on its hook, or the stand's).
    Bike(usize),
    /// The empty "+" hook (buy a bike).
    Plus,
    Bench,
    Mirror,
    /// The front wall's photo wall (4P W-P5).
    PhotoWall,
}

impl RoomItem {
    /// Its name on the focus mark.
    pub fn name(self, stand: usize) -> &'static str {
        match self {
            RoomItem::Bike(i) if i == stand => "Stand",
            RoomItem::Bike(_) => "Bike",
            RoomItem::Plus => "New bike",
            RoomItem::Bench => "Bench",
            RoomItem::Mirror => "Mirror",
            RoomItem::PhotoWall => "Photo wall",
        }
    }
}

/// How long a station's name shows on arrival (s).
pub const LABEL_S: f32 = 1.0;
/// The room views' pitch range when turned (rad).
pub const ROOM_PITCH: (f32, f32) = (-0.45, 0.6);
/// The eye keeps this far inside the room's walls, floor and ceiling (m;
/// 4P W-P1: 0.3 m for every view, the orbit included).
pub const ROOM_MARGIN: f32 = ocw_assets::workshop::CAMERA_MARGIN;

/// The stations of the room in their order (keys 1 – 5, PgUp / PgDn,
/// LT + LB / RB).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Station {
    Overview,
    Wall,
    Stand,
    Bench,
    Mirror,
}

impl Station {
    pub const ALL: [Station; 5] = [
        Station::Overview,
        Station::Wall,
        Station::Stand,
        Station::Bench,
        Station::Mirror,
    ];

    /// The name shown on arrival.
    pub fn name(self) -> &'static str {
        match self {
            Station::Overview => "Workshop",
            Station::Wall => "Bike wall",
            Station::Stand => "Stand",
            Station::Bench => "Bench",
            Station::Mirror => "Mirror",
        }
    }

    /// The station a view belongs to.
    pub fn of(view: View) -> Station {
        match view {
            View::Overview => Station::Overview,
            View::Wall(_) => Station::Wall,
            View::Stand | View::Part(_) => Station::Stand,
            View::Bench => Station::Bench,
            View::Mirror | View::Dress { .. } | View::TryOn => Station::Mirror,
            View::PhotoWall | View::Photo(_) => Station::Overview,
            View::Home | View::Rooms | View::Planned => Station::Overview,
        }
    }
}

/// The room views' zoom range ([`Workshop::room_zoom`]: < 1 closer).
pub const ROOM_ZOOM: (f32, f32) = (0.55, 1.3);

impl Workshop {
    /// Opens the workshop with the garage's bikes, the active one on the
    /// stand, in the overview.
    pub fn open(garage: &Garage, layout: &Layout) -> Self {
        let bikes: Vec<String> = garage.bikes.iter().map(|b| b.id.clone()).collect();
        let stand = bikes.iter().position(|b| *b == garage.active).unwrap_or(0);
        let orbit = Orbit::default();
        let at = Poses {
            layout,
            scale: 1.0,
            yaw: 0.0,
            aspect: 16.0 / 9.0,
        }
        .pose(View::Overview, &orbit);
        Self {
            bikes,
            stand,
            focus: stand,
            plus: false,
            zone: Zone::Stand,
            swap: None,
            hotspot: 0,
            picker: None,
            caption: None,
            cam: CameraMachine::new(View::Overview, at),
            orbit,
            changed: false,
            dress: Dress::default(),
            front_view: false,
            rider_scale: 1.0,
            page_back: false,
            room: false,
            room_zoom: 1.0,
            room_turn: Vec2::ZERO,
            photos: Vec::new(),
            photo_sel: 0,
            arrived: None,
            aspect: 16.0 / 9.0,
            room_sel: None,
            landing: false,
            to_workshop_focus: false,
            to_dressing_focus: false,
            go_ride_focus: false,
        }
    }

    /// The rider is on the stand bike (*Try on the bike*).
    pub fn trying_on(&self) -> bool {
        self.view() == View::TryOn
    }

    /// The character corner is open: editor, picker there, or trying on.
    pub fn dressing(&self) -> bool {
        matches!(self.view(), View::Dress { .. } | View::TryOn)
    }

    fn dress_view(&self) -> View {
        View::Dress {
            front: self.front_view,
            face: false,
            part: None,
        }
    }

    /// The bare head at the mirror (spec §14 Phase 4, 4N Q28): while a
    /// hair, facial-hair, face or glasses slot is chosen in the editor
    /// (not the helmet's and the cap's: they show the helmet), the helmet
    /// hangs on its hook.
    pub fn helmet_off(&self) -> bool {
        use picker::CharSlot as C;
        matches!(self.view(), View::Dress { .. })
            && matches!(
                self.dress.slot(),
                MirrorSlot::Char(
                    C::Hair
                        | C::HairColour
                        | C::Greying
                        | C::Hairline
                        | C::Moustache
                        | C::Beard
                        | C::FacialHairColour
                        | C::Face
                        | C::Eyes
                        | C::Age
                        | C::Glasses
                        | C::GlassesFrame
                        | C::Skin
                        | C::FaceSlider
                        | C::Lips
                        | C::Eyeliner
                        | C::Fringe
                        | C::HairTie
                ) | MirrorSlot::Kit(Slot::Lens)
            )
    }

    /// The editor's view now: the face close-up while a picker of a head
    /// slot is open (spec §14 Phase 4, 4N), else the whole rider.
    fn dress_view_now(&self) -> View {
        let open = self.picker.is_some();
        let face = open && self.dress.slot().frames_face();
        // The selected body part framed while its picker is open (the
        // user, 2026-12-01: "and when selected, have the camera fly
        // there"): the torso, the hands, the legs, the feet.
        let part = (open && !face)
            .then(|| self.dress.slot().region())
            .flatten()
            .and_then(|r| Region::ALL.iter().position(|x| *x == r));
        View::Dress {
            front: self.front_view,
            face,
            part,
        }
    }

    /// The rider hotspots' screen positions as drawn: moved apart where
    /// they overlap (4B *Markers apart*).
    pub fn rider_points(&self, ctx: &Ctx) -> Vec<Option<Vec2>> {
        spread_on_window(self.rider_anchor_points(ctx), ctx.size)
    }

    /// The rider hotspots' anchors on the screen (the body's own points).
    pub fn rider_anchor_points(&self, ctx: &Ctx) -> Vec<Option<Vec2>> {
        let pose = self.pose(ctx.layout);
        ctx.rider_spots
            .iter()
            .map(|p| pose.to_screen(ctx.size, *p))
            .collect()
    }

    /// The part of the rider under `at` (4C *Dressing room*, v7.96: a
    /// click anywhere on the torso, the legs … – the nearest hotspot within
    /// a seventh of the rider's height on the screen; not under the open
    /// picker's panel on the right).
    pub fn rider_hit(&self, ctx: &Ctx, at: Vec2) -> Option<usize> {
        // Not under the open picker: on the right, or on an upright phone
        // below the rider.
        let upright = ctx.size.y > ctx.size.x;
        if self.picker.is_some()
            && (if upright {
                at.y > ctx.size.y * ocw_render::workshop::PORTRAIT_PANEL_TOP
            } else {
                at.x > ctx.size.x * PANEL_LEFT
            })
        {
            return None;
        }
        let points = self.rider_points(ctx);
        let tall = match (
            points.first().copied().flatten(),
            points.last().copied().flatten(),
        ) {
            (Some(head), Some(feet)) => head.distance(feet),
            _ => 0.0,
        };
        // At most a sixth of the window's height around a part: in a
        // close-up the rider is many times the window's height, and a tap
        // beside the body must stay beside (it goes back a step with the
        // page's Back).
        nav::hit(
            &points,
            at,
            (tall / 7.0).clamp(48.0, (ctx.size.y / 6.0).max(48.0)),
        )
    }

    /// Opens the picker of the editor's slot (not *Try on the bike*).
    fn open_mirror_picker(&mut self, ctx: &Ctx) {
        let look = ocw_core::RiderLook {
            character: ctx.character,
            ..ctx.look
        };
        self.picker = match self.dress.slot() {
            MirrorSlot::Char(picker::CharSlot::Glasses) => Some(Picker::glasses(
                picker::glasses_rows(ctx.cat, ctx.garage),
                &look,
            )),
            MirrorSlot::Char(c) => Some(Picker::character(c, &look)),
            MirrorSlot::Kit(slot) => Some(Picker::kit(
                slot,
                picker::kit_rows(ctx.cat, ctx.garage, slot),
                look,
            )),
            MirrorSlot::Design(page) => Some(Picker::designer(page, look)),
            MirrorSlot::Pattern => Some(Picker::patterns(look)),
            MirrorSlot::TryOn => None,
        };
    }

    /// The draft look of the jersey designer, a colour row or the jersey
    /// designs (shown on the rider), if open.
    pub fn design_preview(&self) -> Option<ocw_core::RiderLook> {
        self.picker.as_ref()?.draft_look()
    }

    /// The look the rider shows now (spec 4C): the character with the
    /// picker's focused free choice, and the worn kit's models with the
    /// focused kit row in its slot (the live preview).
    pub fn rider_look(&self, ctx: &Ctx) -> (ocw_core::Character, Vec<String>) {
        self.rider_look_with(ctx, self.picker.as_ref().and_then(|p| p.focused()))
    }

    /// [`Self::rider_look`] with the picker's row `row` instead of the
    /// focused one (the picture of each tile, spec §14 Phase 4, 4N).
    pub fn rider_look_with(
        &self,
        ctx: &Ctx,
        row: Option<&picker::Row>,
    ) -> (ocw_core::Character, Vec<String>) {
        let mut character = ctx.character;
        // A lens chosen on the glasses' colour row (v7.96), live.
        if let Some(d) = self.design_preview() {
            character.lens = d.character.lens;
        }
        let mut kit: Vec<(Slot, String)> = Slot::KIT
            .into_iter()
            .filter_map(|s| {
                let p = ctx.garage.kit_on(ctx.cat, s)?;
                (!p.is_base()).then(|| (s, p.model.clone()))
            })
            .collect();
        // A fixed lens chosen on the colour row: without the self-tinting
        // one, which it replaces (4C).
        if self
            .picker
            .as_ref()
            .is_some_and(|p| p.character == Some(picker::CharSlot::Glasses) && p.on_swatches())
        {
            kit.retain(|(s, _)| *s != Slot::Lens);
        }
        if let Some(row) = row {
            if let Kind::Free(f) = row.kind {
                character = f.apply(character);
                // The free glasses instead of a worn pair (4C).
                if let picker::Free::Glasses(_) = f {
                    kit.retain(|(s, _)| *s != Slot::Glasses);
                }
            } else if let Some(part) = row.part.as_deref().and_then(|id| ctx.cat.get(id))
                && part.slot.is_kit()
            {
                // A lens is shown in glasses: the sport wrap for a rider
                // without any.
                if part.slot == Slot::Lens
                    && character.glasses == 0
                    && !kit.iter().any(|(s, _)| *s == Slot::Glasses)
                {
                    character.glasses = 1;
                }
                kit.retain(|(s, _)| *s != part.slot);
                if !part.is_base() {
                    kit.push((part.slot, part.model.clone()));
                }
            }
        }
        (character, kit.into_iter().map(|(_, m)| m).collect())
    }

    pub fn view(&self) -> View {
        self.cam.view
    }

    /// The camera pose shown now.
    pub fn pose(&self, layout: &Layout) -> Pose {
        let poses = Poses {
            layout,
            scale: self.rider_scale,
            yaw: self.dress.yaw,
            aspect: self.aspect,
        };
        if self.cam.on_start_flight() {
            let p = poses.start_flight(self.cam.progress());
            return Pose {
                eye: inside_room(p.eye, p.target, layout),
                ..p
            };
        }
        let mut goal = poses.pose(self.cam.view, &self.orbit);
        if self.room_turn != Vec2::ZERO && turns_freely(self.cam.view) {
            goal.eye = turned(goal.eye, goal.target, self.room_turn);
        }
        let mut p = self.cam.pose(goal);
        if self.room_zoom != 1.0 && !matches!(self.cam.view, View::Stand) {
            p.eye = p.target + (p.eye - p.target) * self.room_zoom;
        }
        // Every view, the orbit and the moves between them keep the eye
        // inside the room (4P W-P1: the room is closed; shortened along
        // the line of sight, never a jump).
        p.eye = inside_room(p.eye, p.target, layout);
        p
    }

    fn go(&mut self, view: View, layout: &Layout) {
        self.go_for(view, layout, camera::MOVE_S);
    }

    /// Flies to `view` in `dur` seconds from where the camera is now; the
    /// new view starts unturned and unzoomed, and a new station's name
    /// shows on arrival.
    fn go_for(&mut self, view: View, layout: &Layout, dur: f32) {
        let now = self.pose(layout);
        self.to_workshop_focus = false;
        self.to_dressing_focus = false;
        self.go_ride_focus = false;
        self.room_zoom = 1.0;
        self.room_turn = Vec2::ZERO;
        self.room_sel = None;
        if view != self.cam.view && Station::of(view) != Station::of(self.cam.view) {
            self.arrived = Some((Station::of(view).name(), -1.0));
        }
        self.cam.go_for(view, now, dur);
    }

    /// Opens in the start room (spec 3.2.8): at the wall opposite the bikes,
    /// where its list is; `fly`: with the flight at the app's start.
    pub fn at_home(&mut self, layout: &Layout, fly: bool) {
        self.cam = CameraMachine::new(View::Home, self.pose(layout));
        self.arrived = None;
        if fly {
            self.cam.start_flight();
        }
    }

    /// The start room's list opens: the camera turns to the wall, everything
    /// open in the workshop closes.
    pub fn go_home(&mut self, layout: &Layout) {
        self.go_to_wall(View::Home, layout);
    }

    /// Likewise with `view` of the wall ([`View::at_wall`]).
    pub fn go_to_wall(&mut self, view: View, layout: &Layout) {
        if self.view() == view {
            return;
        }
        self.picker = None;
        self.caption = None;
        self.plus = false;
        self.zone = Zone::Stand;
        self.focus = self.stand;
        self.go_for(view, layout, camera::TURN_S);
        self.arrived = None;
    }

    /// The fly-in (the user, 2026-12-01): the camera starts high at the
    /// roller-shutter door (inside the front wall since 4P W-P1; before,
    /// outside the room's open side) and flies in to the current view;
    /// any input ends it.
    pub fn fly_in(&mut self, layout: &Layout) {
        let goal = self.pose(layout);
        let (lo, hi) = layout.camera_box();
        let door = layout.shutter.0;
        let start = Pose {
            eye: Vec3::new(door.x, 2.4, ocw_assets::workshop::FRONT_Z - 0.35).clamp(lo, hi),
            target: goal.target,
            fov: goal.fov,
        };
        self.cam.fly_in(start);
        self.arrived = Some((Station::of(self.cam.view).name(), -1.0));
    }

    /// The room's selectable items and where they are on the window.
    pub fn room_items(&self, ctx: &Ctx) -> Vec<(RoomItem, Option<Vec2>)> {
        let pose = self.pose(ctx.layout);
        let all = (0..ctx.boxes.len()).map(RoomItem::Bike).chain([
            RoomItem::Plus,
            RoomItem::Bench,
            RoomItem::Mirror,
            RoomItem::PhotoWall,
        ]);
        all.filter_map(|it| Self::room_item_pos(ctx, it).map(|p| (it, p)))
            .map(|(it, p)| {
                let at = pose
                    .to_screen(ctx.size, p)
                    .filter(|a| a.x >= 0.0 && a.y >= 0.0 && a.x <= ctx.size.x && a.y <= ctx.size.y);
                (it, at)
            })
            .collect()
    }

    /// Where a room item is (world).
    pub fn room_item_pos(ctx: &Ctx, item: RoomItem) -> Option<Vec3> {
        let l = ctx.layout;
        match item {
            RoomItem::Bike(i) => ctx
                .boxes
                .get(i)
                .map(|c| c.iter().copied().sum::<Vec3>() / 8.0),
            RoomItem::Plus => l.hooks.last().map(|h| h.bike.0),
            RoomItem::Bench => Some(l.bench + Vec3::Y * 0.3),
            RoomItem::Mirror => Some(l.mirror),
            RoomItem::PhotoWall => Some(ocw_assets::workshop::decor::photo_wall_area(l).0),
        }
    }

    /// The room's item under `at` (a bike's box, the "+" hook, the bench,
    /// the mirror).
    pub fn room_item_at(&self, ctx: &Ctx, at: Vec2) -> Option<RoomItem> {
        let l = ctx.layout;
        if let Some(i) = nav::hit_rect(&self.bike_rects(ctx), at) {
            return Some(RoomItem::Bike(i));
        }
        if self.plus_rect(ctx).is_some_and(|r| inside(r, at)) {
            return Some(RoomItem::Plus);
        }
        if self
            .zone_rect(ctx, l.bench, Vec3::new(0.5, 0.6, 1.0))
            .is_some_and(|r| inside(r, at))
        {
            return Some(RoomItem::Bench);
        }
        if self
            .zone_rect(ctx, l.mirror, Vec3::new(0.3, 0.9, 0.6))
            .is_some_and(|r| inside(r, at))
        {
            return Some(RoomItem::Mirror);
        }
        let (c, size) = ocw_assets::workshop::decor::photo_wall_area(l);
        if self
            .zone_rect(ctx, c, Vec3::new(size.x * 0.5, size.y * 0.5, 0.05))
            .is_some_and(|r| inside(r, at))
        {
            return Some(RoomItem::PhotoWall);
        }
        None
    }

    /// In the dressing room: the room's other station under `at` – a
    /// bike, the "+" hook, the bench seen behind the rider (not the mirror:
    /// the rider stands at it).
    fn station_at(&self, ctx: &Ctx, at: Vec2) -> Option<RoomItem> {
        self.room_item_at(ctx, at)
            .filter(|it| *it != RoomItem::Mirror)
    }

    /// The room's item nearest the window's middle.
    fn nearest_middle(&self, ctx: &Ctx) -> Option<RoomItem> {
        let mid = ctx.size / 2.0;
        self.room_items(ctx)
            .into_iter()
            .filter_map(|(it, p)| p.map(|p| (it, p.distance(mid))))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(it, _)| it)
    }

    /// Whether "Dressing room ›" shows (spec 4C *To the dressing room*):
    /// at the stand and in the room's views, not during the fly-in, not
    /// over an open picker or dialog (the stand's list lies at the right).
    pub fn shows_to_dressing(&self) -> bool {
        matches!(
            self.view(),
            View::Stand | View::Part(_) | View::Overview | View::Wall(_) | View::Bench
        ) && !self.cam.flying_in()
            && self.picker.is_none()
    }

    /// Straight into the dressing room (the stand's and the room's
    /// "Dressing room ›"; the flight of a station).
    pub fn to_dressing(&mut self, layout: &Layout) {
        self.picker = None;
        self.caption = None;
        self.plus = false;
        self.zone = Zone::Mirror;
        let v = self.dress_view();
        self.go_for(v, layout, camera::FLY_S);
    }

    /// Whether the garage door's "Go Ride! 🚴🏻" shows (spec 4C *Go
    /// Ride*): where "Dressing room ›" shows – the stand and the room's
    /// views, not during the fly-in, not over an open picker – and only
    /// with a ride behind the scene (not opened from the account page).
    pub fn shows_go_ride(&self) -> bool {
        self.shows_to_dressing() && !self.page_back
    }

    /// Where the door's "Go Ride! 🚴🏻" sign is on the window now: `None`
    /// where it does not show or the door is out of the picture.
    pub fn go_ride_spot(&self, ctx: &Ctx) -> Option<Vec2> {
        self.shows_go_ride()
            .then(|| go_ride_point(&self.pose(ctx.layout), ctx.layout, ctx.size))
    }

    /// The edge buttons' points appended to `points` (their indices):
    /// "Dressing room ›" and "Go Ride! 🚴🏻", where they show.
    fn edge_buttons(
        &self,
        ctx: &Ctx,
        points: &mut Vec<Option<Vec2>>,
    ) -> (Option<usize>, Option<usize>) {
        let dressing = self.shows_to_dressing().then(|| {
            points.push(Some(to_dressing_point(ctx.size)));
            points.len() - 1
        });
        let ride = self.go_ride_spot(ctx).map(|at| {
            points.push(Some(at));
            points.len() - 1
        });
        (dressing, ride)
    }

    /// The focus moved to `next` of a ring with the edge buttons: whether
    /// it is on one of them now (their focus flags set).
    fn focus_edge(
        &mut self,
        next: Option<usize>,
        dressing: Option<usize>,
        ride: Option<usize>,
    ) -> bool {
        let (d, r) = (
            next.is_some() && next == dressing,
            next.is_some() && next == ride,
        );
        self.to_dressing_focus = d;
        self.go_ride_focus = r;
        d || r
    }

    /// Moves the room's focus to the nearest item in `dir` (on the window,
    /// as the camera is turned now); "Dressing room ›" at the right edge
    /// and "Go Ride! 🚴🏻" at the top are among them.
    fn room_step(&mut self, ctx: &Ctx, dir: Dir) {
        let items = self.room_items(ctx);
        let mut points: Vec<Option<Vec2>> = items.iter().map(|(_, p)| *p).collect();
        let (button, ride) = self.edge_buttons(ctx, &mut points);
        let cur = self.room_sel.or_else(|| self.nearest_middle(ctx));
        let from = match (self.to_dressing_focus, button, self.go_ride_focus, ride) {
            (true, Some(b), ..) => b,
            (_, _, true, Some(r)) => r,
            _ => {
                let Some(cur) = cur else {
                    return;
                };
                let Some(from) = items.iter().position(|(it, _)| *it == cur) else {
                    self.room_sel = self.nearest_middle(ctx);
                    return;
                };
                from
            }
        };
        let next = edges_next(&points, from, dir, button, ride);
        if (self.to_dressing_focus || self.go_ride_focus) && next.is_none() {
            return;
        }
        if self.focus_edge(next, button, ride) {
            return;
        }
        let Some(cur) = cur else {
            return;
        };
        self.room_sel = Some(match next {
            Some(i) => items[i].0,
            None => cur,
        });
        if let Some(RoomItem::Bike(i)) = self.room_sel {
            self.focus = i;
        }
        self.plus = self.room_sel == Some(RoomItem::Plus);
    }

    /// Selects a room item (a click, a tap, Enter / A on the focus): the
    /// camera flies to it – the stand, a hung bike on the wall, the bench,
    /// the mirror; at the wall the bike in front goes onto the stand, at
    /// the bench the catalogue opens, at the mirror the dressing room.
    fn select_room(&mut self, item: RoomItem, ctx: &Ctx) {
        let l = ctx.layout;
        match item {
            RoomItem::Bike(i) if i == self.stand => {
                self.plus = false;
                self.go_station(Station::Stand, l);
            }
            RoomItem::Bike(i) => {
                self.plus = false;
                self.focus = i;
                if self.view() == View::Wall(i) {
                    self.start_swap(i, l);
                } else {
                    self.zone = Zone::Wall;
                    self.picker = None;
                    self.go_for(View::Wall(i), l, camera::FLY_S);
                    self.room_sel = Some(RoomItem::Bike(i));
                }
            }
            RoomItem::Plus => {
                self.plus = true;
                self.open_catalogue(true, ctx);
            }
            RoomItem::Bench => {
                if self.view() == View::Bench {
                    self.open_catalogue(false, ctx);
                } else {
                    self.go_station(Station::Bench, l);
                    self.enter_zone_caption(Zone::Bench);
                }
            }
            RoomItem::Mirror => {
                if self.view() == View::Mirror {
                    self.caption = None;
                    self.zone = Zone::Mirror;
                    let v = self.dress_view();
                    self.go(v, l);
                } else {
                    self.go_station(Station::Mirror, l);
                    self.enter_zone_caption(Zone::Mirror);
                }
            }
            RoomItem::PhotoWall => {
                self.picker = None;
                self.go_for(View::PhotoWall, l, camera::FLY_S);
            }
        }
    }

    /// The photo wall's photos on the window (4P W-P5).
    pub fn photo_points(&self, ctx: &Ctx) -> Vec<Option<Vec2>> {
        let pose = self.pose(ctx.layout);
        self.photos
            .iter()
            .map(|p| pose.to_screen(ctx.size, *p))
            .collect()
    }

    /// The photo wall's keys, pad and taps (4P W-P5, Q39: automatic, no
    /// pinning): the arrows move the focus from photo to photo, Enter / A
    /// or a tap shows one large, Back returns.
    fn photo_act(&mut self, a: Act, ctx: &Ctx) -> bool {
        let l = ctx.layout;
        let n = self.photos.len();
        match (self.view(), a) {
            (View::PhotoWall, Act::Left | Act::Right | Act::Up | Act::Down) if n > 0 => {
                let dir = match a {
                    Act::Left => Dir::Left,
                    Act::Right => Dir::Right,
                    Act::Up => Dir::Up,
                    _ => Dir::Down,
                };
                let pts = self.photo_points(ctx);
                if let Some(i) = nav::next_in_direction(&pts, self.photo_sel.min(n - 1), dir) {
                    self.photo_sel = i;
                }
                true
            }
            (View::PhotoWall, Act::Confirm) if n > 0 => {
                let p = self.photos[self.photo_sel.min(n - 1)];
                self.go(View::Photo(p), l);
                true
            }
            (View::PhotoWall, Act::Activate(at)) => {
                if let Some(i) = nav::hit(&self.photo_points(ctx), at, 0.0) {
                    self.photo_sel = i;
                    self.go(View::Photo(self.photos[i]), l);
                }
                true
            }
            (View::Photo(_), Act::Left | Act::Right) if n > 0 => {
                // The next or previous photo, large.
                let d = if a == Act::Right { 1 } else { n - 1 };
                self.photo_sel = (self.photo_sel + d) % n;
                self.go(View::Photo(self.photos[self.photo_sel]), l);
                true
            }
            (View::Photo(_), Act::Back | Act::BackButton) => {
                self.go(View::PhotoWall, l);
                true
            }
            (View::Photo(_), Act::Activate(_)) => {
                self.go(View::PhotoWall, l);
                true
            }
            (View::PhotoWall, Act::Back | Act::BackButton) => false,
            (View::PhotoWall | View::Photo(_), _) => true,
            _ => false,
        }
    }

    /// Flies to station `st` (a tap on it, Enter on its focus, scripts):
    /// its view, the picker closed.
    pub fn go_station(&mut self, st: Station, layout: &Layout) {
        self.picker = None;
        self.caption = None;
        match st {
            Station::Overview => {
                self.focus = self.stand;
                self.plus = false;
                self.zone = Zone::Stand;
                self.go_for(View::Overview, layout, camera::FLY_S);
            }
            Station::Wall => {
                self.zone = Zone::Wall;
                if self.focus == self.stand {
                    self.focus = self.cycle_order().get(1).copied().unwrap_or(self.stand);
                }
                let v = if self.focus == self.stand {
                    View::Overview
                } else {
                    View::Wall(self.focus)
                };
                self.go_for(v, layout, camera::FLY_S);
            }
            Station::Stand => {
                self.zone = Zone::Stand;
                self.focus = self.stand;
                self.go_for(View::Stand, layout, camera::FLY_S);
            }
            Station::Bench => {
                self.zone = Zone::Bench;
                self.go_for(View::Bench, layout, camera::FLY_S);
            }
            Station::Mirror => {
                self.zone = Zone::Mirror;
                self.go_for(View::Mirror, layout, camera::FLY_S);
            }
        }
    }

    fn stand_bike<'g>(&self, g: &'g Garage) -> Option<&'g Bike> {
        g.bike(self.bikes.get(self.stand)?)
    }

    /// Advances time: the camera move, the orbit's inertia, the swap.
    pub fn tick(&mut self, dt: f32) -> Vec<Out> {
        self.cam.update(dt);
        if !self.cam.moving() || self.cam.progress() >= 2.0 / 3.0 {
            self.landing = false;
        }
        // The station's name: from the arrival on, for LABEL_S.
        if let Some((name, t)) = self.arrived {
            self.arrived = if self.cam.moving() {
                Some((name, -1.0))
            } else if t < 0.0 {
                Some((name, 0.0))
            } else if t + dt < LABEL_S {
                Some((name, t + dt))
            } else {
                None
            };
        }
        self.orbit.update(dt);
        let mut out = Vec::new();
        if let Some(s) = &mut self.swap {
            s.t += dt;
            if s.t >= SWAP_S {
                let to = s.to;
                self.swap = None;
                // The focus goes to the new stand bike once the camera stops.
                self.room_sel = None;
                self.stand = to;
                self.focus = to;
                self.hotspot = 0;
                self.changed = true;
                out.push(Out::Line(format!("bikes.select {}", self.bikes[to])));
            }
        }
        out
    }

    /// The order ← / → cycle through: the stand's bike, then the hooks.
    fn cycle_order(&self) -> Vec<usize> {
        std::iter::once(self.stand)
            .chain((0..self.bikes.len()).filter(|i| *i != self.stand))
            .collect()
    }

    fn cycle(&mut self, d: isize, layout: &Layout) {
        let order = self.cycle_order();
        let at = order.iter().position(|i| *i == self.focus).unwrap_or(0) as isize;
        self.focus = order[(at + d).rem_euclid(order.len() as isize) as usize];
        self.plus = false;
        self.focus_bike(self.focus, layout);
    }

    fn focus_bike(&mut self, i: usize, layout: &Layout) {
        self.focus = i;
        if i == self.stand {
            self.zone = Zone::Stand;
            self.go(View::Overview, layout);
        } else {
            self.zone = Zone::Wall;
            self.go(View::Wall(i), layout);
        }
    }

    /// The caption a zone shows when it is entered (the bench, the mirror).
    fn enter_zone_caption(&mut self, z: Zone) {
        self.caption = match z {
            Zone::Bench => Some(
                "The bench: Confirm for the catalogue – framesets as new bikes, complete builds, the spare parts on the shelf, selling a bike."
                    .into(),
            ),
            Zone::Mirror => Some(
                "The changing corner: Confirm to dress your rider – body, skin, face, hair, glasses (free) and kit (hearts) – and to try it on the bike."
                    .into(),
            ),
            _ => None,
        };
    }

    fn enter_zone(&mut self, z: Zone, layout: &Layout) {
        self.caption = None;
        self.zone = z;
        match z {
            Zone::Wall => {
                if self.focus == self.stand {
                    self.focus = self.cycle_order().get(1).copied().unwrap_or(self.stand);
                }
                let v = if self.focus == self.stand {
                    View::Overview
                } else {
                    View::Wall(self.focus)
                };
                self.go(v, layout);
            }
            Zone::Stand => {
                self.focus = self.stand;
                self.go(View::Overview, layout);
            }
            Zone::Bench => {
                self.caption = Some(
                    "The bench: Confirm for the catalogue – framesets as new bikes, complete builds, the spare parts on the shelf, selling a bike."
                        .into(),
                );
                self.go(View::Bench, layout);
            }
            Zone::Mirror => {
                self.caption = Some(
                    "The changing corner: Confirm to dress your rider – body, skin, face, hair, glasses (free) and kit (hearts) – and to try it on the bike."
                        .into(),
                );
                self.go(View::Mirror, layout);
            }
        }
    }

    fn start_swap(&mut self, to: usize, layout: &Layout) {
        if to == self.stand || to >= self.bikes.len() {
            return;
        }
        self.swap = Some(Swap {
            from: self.stand,
            to,
            t: 0.0,
        });
        self.zone = Zone::Stand;
        self.go(View::Overview, layout);
    }

    fn open_stand(&mut self, layout: &Layout) {
        self.zone = Zone::Stand;
        self.focus = self.stand;
        self.caption = None;
        self.go(View::Stand, layout);
    }

    fn open_picker(&mut self, ctx: &Ctx) {
        let Some((slot, anchor)) = ctx.anchors.get(self.hotspot).copied() else {
            return;
        };
        let Some(bike) = self.stand_bike(ctx.garage) else {
            return;
        };
        self.picker = Some(Picker::new(
            slot,
            picker::rows(ctx.cat, ctx.garage, bike, slot),
        ));
        self.go(View::Part(anchor), ctx.layout);
    }

    /// The hotspots' screen positions as drawn: moved apart where they
    /// overlap (4B *Markers apart*; `None`: behind the camera).
    pub fn hotspot_points(&self, ctx: &Ctx) -> Vec<Option<Vec2>> {
        spread_on_window(self.hotspot_anchor_points(ctx), ctx.size)
    }

    /// The hotspots' anchors on the screen (the parts' own points).
    pub fn hotspot_anchor_points(&self, ctx: &Ctx) -> Vec<Option<Vec2>> {
        let pose = self.pose(ctx.layout);
        ctx.anchors
            .iter()
            .map(|(_, p)| pose.to_screen(ctx.size, *p))
            .collect()
    }

    /// The bikes' screen boxes.
    pub fn bike_rects(&self, ctx: &Ctx) -> Vec<Option<Rect>> {
        let pose = self.pose(ctx.layout);
        ctx.boxes
            .iter()
            .map(|c| nav::bounds(c.iter().map(|p| pose.to_screen(ctx.size, *p))))
            .collect()
    }

    fn zone_rect(&self, ctx: &Ctx, at: Vec3, half: Vec3) -> Option<Rect> {
        let pose = self.pose(ctx.layout);
        let corners = (0..8).map(|i| {
            let s = Vec3::new(
                if i & 1 == 0 { -1.0 } else { 1.0 },
                if i & 2 == 0 { -1.0 } else { 1.0 },
                if i & 4 == 0 { -1.0 } else { 1.0 },
            );
            pose.to_screen(ctx.size, at + half * s)
        });
        nav::bounds(corners)
    }

    /// Applies the actions of one frame.
    pub fn update(&mut self, acts: &[Act], ctx: &Ctx) -> Vec<Out> {
        self.rider_scale = ctx.character.scale();
        if ctx.size.x > 0.0 && ctx.size.y > 0.0 {
            self.aspect = ctx.size.x / ctx.size.y;
        }
        // No purchase question stays open while the account answers (one
        // opened just before the wait): it would pay a second time.
        if ctx.waiting
            && let Some(p) = &mut self.picker
            && p.dialog.as_ref().is_some_and(picker::Dialog::buys)
        {
            p.dialog = None;
        }
        let mut out = Vec::new();
        let had_picker = self.picker.is_some();
        for a in acts {
            if self.swap.is_some() {
                // The swap plays out; input waits.
                continue;
            }
            // Any input ends the fly-in (a hover does not).
            if self.cam.flying_in() && !matches!(a, Act::Point(_)) {
                self.cam.finish();
            }
            if let Some(o) = self.act(*a, ctx) {
                out.push(o);
            }
        }
        if !had_picker && self.picker.is_some() && self.cam.moving() {
            self.landing = true;
        }
        if self.picker.is_none() || !self.cam.moving() || self.cam.progress() >= 2.0 / 3.0 {
            self.landing = false;
        }
        // The hooks follow the garage (a bike bought or sold at the bench).
        self.sync_bikes(ctx.garage);
        // The room's focus: the item nearest the middle once the camera
        // stopped (where the keys and the pad start).
        if turns_freely(self.view()) && !self.cam.moving() && self.picker.is_none() {
            if self.room_sel.is_none() {
                // The station's own item (the stand bike in the overview,
                // the bike in front at the wall, the bench, the mirror),
                // else the one nearest the middle.
                let own = match self.view() {
                    View::Overview => Some(RoomItem::Bike(self.stand)),
                    View::Wall(i) => Some(RoomItem::Bike(i)),
                    View::Bench => Some(RoomItem::Bench),
                    View::Mirror => Some(RoomItem::Mirror),
                    _ => None,
                };
                let items = self.room_items(ctx);
                self.room_sel = own
                    .filter(|it| items.iter().any(|(i, p)| i == it && p.is_some()))
                    .or_else(|| self.nearest_middle(ctx));
            }
        } else if !turns_freely(self.view()) {
            self.room_sel = None;
        }
        // The picker's rows follow the garage (after a purchase …).
        let bike = self
            .bikes
            .get(self.stand)
            .and_then(|id| ctx.garage.bike(id));
        if let Some(p) = &mut self.picker
            && let Some(page) = p.bench
        {
            p.refresh(bench::rows(ctx.cat, ctx.garage, page));
        } else if let Some(p) = &mut self.picker
            && p.character == Some(picker::CharSlot::Glasses)
        {
            p.refresh(picker::glasses_rows(ctx.cat, ctx.garage));
        } else if let (Some(p), Some(bike)) = (&mut self.picker, bike)
            && p.character.is_none()
            && !p.is_designer()
            && !p.is_patterns()
        {
            p.refresh(picker::rows(ctx.cat, ctx.garage, bike, p.slot));
        }
        self.hotspot = self.hotspot.min(ctx.anchors.len().saturating_sub(1));
        // The editor frames the head while a head slot's picker is open.
        if matches!(self.view(), View::Dress { .. }) {
            let want = self.dress_view_now();
            if want != self.view() {
                self.go(want, ctx.layout);
            }
        }
        out
    }

    /// The hooks after the garage changed (spec 4D): a bike bought hangs on
    /// a new hook at the end of the row (where the "+" was), a sold one's
    /// hook goes; the stand keeps its bike (the garage's active one if its
    /// own was sold).
    fn sync_bikes(&mut self, g: &Garage) {
        let ids: Vec<String> = g.bikes.iter().map(|b| b.id.clone()).collect();
        // The same bikes in another order are no change: the hooks keep
        // theirs. (Signed in with the scene open, the account's garage may
        // list them differently; taken as a change on every frame, it held
        // the chosen part of the bike at the first one.)
        let same = ids.len() == self.bikes.len() && ids.iter().all(|b| self.bikes.contains(b));
        if same || self.swap.is_some() {
            return;
        }
        let on_stand = self.bikes.get(self.stand).cloned();
        let focused = self.bikes.get(self.focus).cloned();
        let mut list: Vec<String> = self
            .bikes
            .iter()
            .filter(|b| ids.contains(b))
            .cloned()
            .collect();
        let new: Vec<String> = ids.iter().filter(|b| !list.contains(b)).cloned().collect();
        list.extend(new.iter().cloned());
        self.bikes = list;
        let at = |id: &Option<String>| {
            id.as_ref()
                .and_then(|i| self.bikes.iter().position(|b| b == i))
        };
        self.stand = at(&on_stand)
            .or_else(|| self.bikes.iter().position(|b| *b == g.active))
            .unwrap_or(0);
        self.focus = at(&focused).unwrap_or(self.stand);
        if let Some(id) = new.last()
            && let Some(b) = g.bike(id)
        {
            self.caption = Some(format!(
                "The {} hangs on a new hook – Confirm on it to put it on the stand and build it up.",
                g.label(ocw_assets::shipped::catalogue(), b)
            ));
        }
        self.hotspot = 0;
    }

    /// The garage's active bike changed outside the scene (the start room,
    /// spec 3.2.8): it is on the stand. A running swap ends by itself.
    pub fn put_active_on_stand(&mut self, g: &Garage) {
        self.sync_bikes(g);
        if self.swap.is_none()
            && let Some(i) = self.bikes.iter().position(|b| *b == g.active)
            && i != self.stand
        {
            // The focus goes to it, as after a swap.
            self.room_sel = None;
            self.stand = i;
            self.focus = i;
            self.hotspot = 0;
        }
    }

    /// Opens a page of the bench catalogue (spec 4D).
    fn open_bench(&mut self, page: BenchPage, ctx: &Ctx) {
        let pinned = self.picker.as_ref().and_then(|p| p.pinned.clone());
        let mut p = Picker::bench(page, bench::rows(ctx.cat, ctx.garage, page));
        p.pinned = pinned;
        self.picker = Some(p);
    }

    /// The bench's catalogue from the bench, or from the "+" hook (the
    /// camera on the hook, where the new bike will hang).
    fn open_catalogue(&mut self, from_plus: bool, ctx: &Ctx) {
        self.caption = None;
        if from_plus {
            self.zone = Zone::Wall;
            self.go(View::Wall(self.bikes.len()), ctx.layout);
        } else {
            self.zone = Zone::Bench;
            self.go(View::Bench, ctx.layout);
        }
        self.open_bench(BenchPage::Top, ctx);
    }

    fn line(&mut self, line: String) -> Option<Out> {
        self.changed = true;
        Some(Out::Line(line))
    }

    /// The garage door's "Go Ride! 🚴🏻" (spec 4C *Go Ride*): leaves the
    /// workshop as Back from the overview does – the changes applied – but
    /// into the ride, not the menu.
    pub fn go_ride(&mut self) -> Option<Out> {
        self.picker = None;
        self.go_ride_focus = false;
        self.leave(Some(GO_RIDE_THEN.into()))
    }

    fn leave(&mut self, then: Option<String>) -> Option<Out> {
        Some(Out::Leave {
            apply: self.changed,
            then,
        })
    }

    /// `at` hits nothing of the scene's: no marker, no part of the body,
    /// no bike, not the open panel (a tap there goes back a step when the
    /// page has the way back, [`Self::page_back`]).
    fn beside(&self, ctx: &Ctx, at: Vec2) -> bool {
        let upright = ctx.size.y > ctx.size.x;
        let on_panel = |s: &Self| {
            s.picker.is_some()
                && (if upright {
                    at.y > ctx.size.y * ocw_render::workshop::PORTRAIT_PANEL_TOP
                } else {
                    at.x > ctx.size.x * PANEL_LEFT
                })
        };
        if on_panel(self) || self.picker.as_ref().is_some_and(|p| p.dialog.is_some()) {
            return false;
        }
        match self.view() {
            View::Stand => {
                nav::hit(&self.hotspot_points(ctx), at, 0.0).is_none()
                    && nav::hit_rect(&self.bike_rects(ctx), at) != Some(self.stand)
            }
            View::Part(_) | View::Bench => true,
            // The dressing room (spec 4C *Back to the workshop*): beside the
            // body – and, without a picker, beside the room's other
            // stations seen behind it (a tap there flies there) – goes
            // back a step: the picker closes, else the room.
            View::Dress { .. } => {
                self.rider_hit(ctx, at).is_none()
                    && (self.picker.is_some() || self.station_at(ctx, at).is_none())
            }
            // The room: a tap there picks a bike or a zone; never leaves.
            _ => false,
        }
    }

    fn act(&mut self, a: Act, ctx: &Ctx) -> Option<Out> {
        let l = ctx.layout;
        // Backspace takes a digit of the race number away; everywhere else
        // it goes back.
        let a = match a {
            Act::Erase if !self.picker.as_ref().is_some_and(Picker::on_number) => Act::Back,
            a => a,
        };
        // A tap or a click on "Dressing room ›" (at the right edge): the
        // dressing room – also when the button's own click does not come
        // (on a phone's touch the scene's tap came first and missed it).
        // A part's marker drawn there wins (an upright phone at the
        // stand: the paint's marker under the button; 4B *Markers apart*).
        let on_marker = |s: &Self, at: Vec2| {
            s.view() == View::Stand && nav::hit(&s.hotspot_points(ctx), at, 0.0).is_some()
        };
        if let Act::Activate(at) = a
            && self.shows_to_dressing()
            && to_dressing_hit(ctx.size, at)
            && !on_marker(self, at)
        {
            self.to_dressing(l);
            return None;
        }
        // The garage door's "Go Ride! 🚴🏻" sign (on the door), its click or a tap
        // there: out of the workshop and riding – not where a part's marker
        // is drawn over it (an upright phone at the stand: the frame's
        // marker on the sign; the marker wins, 4B *Markers apart*).
        if let Act::Activate(at) = a
            && self.shows_go_ride()
            && go_ride_hit(&self.pose(l), l, ctx.size, at)
            && !on_marker(self, at)
        {
            return self.go_ride();
        }
        if a == Act::GoRide {
            return if self.page_back { None } else { self.go_ride() };
        }
        // At the start room's wall the list has the input: only a way into
        // the workshop (a script's station, the dressing room) moves.
        if self.view().at_wall()
            && !matches!(
                a,
                Act::Station(_) | Act::ToDressing | Act::PhotoWall | Act::Section(_)
            )
        {
            return None;
        }
        // The page has the way back: Back never leaves the scene (no ride
        // behind it), a tap beside everything goes back a step.
        if self.page_back {
            if let Act::Activate(at) = a
                && !self.cam.moving()
                && self.beside(ctx, at)
            {
                return self.act(Act::Back, ctx);
            }
            if matches!(a, Act::Back | Act::BackButton)
                && self.picker.is_none()
                && matches!(self.view(), View::Overview | View::Wall(_))
            {
                return self.room.then_some(Out::ToList);
            }
        }
        if a == Act::ResetView {
            self.orbit = Orbit::default();
            self.room_zoom = 1.0;
            return None;
        }
        if self.photo_act(a, ctx) {
            return None;
        }
        match a {
            Act::PhotoWall => {
                self.picker = None;
                self.go_for(View::PhotoWall, l, camera::FLY_S);
                return None;
            }
            Act::Station(i) if i < Station::ALL.len() => {
                self.go_station(Station::ALL[i], l);
                return None;
            }
            Act::ToDressing => {
                if !self.dressing() {
                    self.to_dressing(l);
                }
                return None;
            }
            // A drag turns the room views freely (the stand orbits, the
            // dressing room turns the rider, as before).
            Act::Orbit(d, _) if turns_freely(self.view()) && self.picker.is_none() => {
                self.room_turn.x += d.x;
                self.room_turn.y = (self.room_turn.y + d.y).clamp(ROOM_PITCH.0, ROOM_PITCH.1);
                return None;
            }
            _ => {}
        }
        // A pinch (the wheel, + / −) outside the stand's orbit: the room's
        // zoom – in the dressing room also with its picker open (on the
        // stand, a part's list keeps the wheel).
        if let Act::Zoom(z) = a
            && !matches!(self.view(), View::Stand)
            && (self.picker.is_none() || matches!(self.view(), View::Dress { .. }))
            && self.picker.as_ref().is_none_or(|p| p.dialog.is_none())
        {
            self.room_zoom = (self.room_zoom * 0.88f32.powf(z)).clamp(ROOM_ZOOM.0, ROOM_ZOOM.1);
            return None;
        }
        if let Act::Catalogue { plus } = a {
            self.picker = None;
            self.plus = plus;
            self.open_catalogue(plus, ctx);
            if plus {
                self.room_sel = Some(RoomItem::Plus);
            }
            return None;
        }
        // The dressing room's tabs and the body (4C *Dressing room*,
        // v7.96): a tab, a slot of the tab, Tab / LT / RT, a click on a
        // part of the rider – also while a picker is open (not over its
        // dialog).
        if matches!(self.view(), View::Dress { .. })
            && self.picker.as_ref().is_none_or(|p| p.dialog.is_none())
        {
            match a {
                Act::Section(i) if i < Section::ALL.len() => {
                    self.dress.select_section(i);
                    self.dress_open(ctx);
                    return None;
                }
                Act::Tab(i) => {
                    self.dress.select_slot(i);
                    self.dress_open(ctx);
                    return None;
                }
                Act::SectionPrev | Act::SectionNext => {
                    let d = if a == Act::SectionNext { 1 } else { -1 };
                    self.dress.step_section(d);
                    // Try on the bike only by its tab or Confirm.
                    if self.dress.section() == Section::TryOn {
                        self.dress.step_section(d);
                    }
                    self.dress_open(ctx);
                    return None;
                }
                Act::Activate(at) if self.picker.is_some() => {
                    if let Some(i) = self.rider_hit(ctx, at) {
                        self.dress.focus(i);
                        self.dress_open(ctx);
                    }
                    return None;
                }
                Act::Point(at) if self.picker.is_some() => {
                    if let Some(i) = self.rider_hit(ctx, at) {
                        self.dress.hotspot = i;
                    }
                    return None;
                }
                _ => {}
            }
        }
        // The picker and its dialog.
        if let Some(p) = &mut self.picker {
            if let Some(d) = &mut p.dialog {
                let n = d.buttons.len();
                match a {
                    Act::Up | Act::Left => d.focus = (d.focus + n - 1) % n,
                    Act::Down | Act::Right => d.focus = (d.focus + 1) % n,
                    Act::Button(i) if i < n => {
                        d.focus = i;
                        return self.press_dialog();
                    }
                    Act::Confirm => return self.press_dialog(),
                    Act::Back | Act::BackButton => p.dialog = None,
                    _ => {}
                }
                return None;
            }
            // The bench catalogue (spec 4D): pages, then the dialogs.
            if let Some(page) = p.bench {
                match a {
                    Act::Up => p.step(-1),
                    Act::Down => p.step(1),
                    Act::Row(i) if i < p.rows.len() => p.focus = i,
                    Act::Compare => p.toggle_pin(),
                    Act::Confirm | Act::Action | Act::RowClick(_) => {
                        if let Act::RowClick(i) = a {
                            if i >= p.rows.len() {
                                return None;
                            }
                            p.focus = i;
                        }
                        if let Some(Kind::Page(next)) = p.focused().map(|r| r.kind.clone()) {
                            self.open_bench(next, ctx);
                        } else {
                            self.open_dialog(ctx);
                        }
                    }
                    Act::Back | Act::BackButton => match page.parent() {
                        Some(up) => {
                            self.open_bench(up, ctx);
                            if let Some(p) = &mut self.picker {
                                // The row of the page we came from.
                                p.focus = p
                                    .rows
                                    .iter()
                                    .position(|r| r.kind == Kind::Page(page))
                                    .unwrap_or(0);
                            }
                        }
                        None => self.picker = None,
                    },
                    _ => {}
                }
                return None;
            }
            // A kit picker's swatch row above its tiles (4N Q30 (a)): the
            // arrows move between the row and the tiles and along each,
            // the selected colour shows live on the rider; Confirm on the
            // row applies it (free), the pointer's hover selects, a click
            // applies.
            if p.swatches.is_some() {
                use ocw_client::part_tiles::Dir;
                let dir = match a {
                    Act::Up => Some(Dir::Up),
                    Act::Down => Some(Dir::Down),
                    Act::Left => Some(Dir::Left),
                    Act::Right => Some(Dir::Right),
                    _ => None,
                };
                let apply = |w: &mut Self| {
                    let p = w.picker.as_mut()?;
                    // The colour only (the focused tile is a preview).
                    let draft = p.design.map(|(_, l)| l)?;
                    let field = p.swatches.as_ref()?.field;
                    // The press makes the colour the rider's (spec 4R).
                    p.swatch_chosen();
                    w.caption =
                        Some("Colour applied – free, looks only, and seen by everyone.".into());
                    w.line(field.apply_line(&draft))
                };
                match a {
                    _ if dir.is_some() => {
                        p.step_swatched(dir.expect("checked"));
                        return None;
                    }
                    Act::Swatch(i) => {
                        p.focus_swatch(i);
                        return None;
                    }
                    Act::SwatchClick(i) => {
                        p.focus_swatch(i);
                        return apply(self);
                    }
                    Act::Confirm | Act::Action if p.on_swatches() => return apply(self),
                    Act::Row(i) if i < p.rows.len() => {
                        p.focus_tile(i);
                        return None;
                    }
                    Act::RowClick(i) if i < p.rows.len() => p.focus_tile(i),
                    _ => {}
                }
            }
            // The jersey designer: ← / → change the focused field.
            if let Some((_, draft)) = p.design.filter(|_| p.swatches.is_none()) {
                let on_field = p.design_field().is_some();
                // A field's value is changed on purpose (← / →, ‹ ›, typed),
                // never by a hover: it stays a preview while the pointer
                // moves about – to √, to the on-screen keys – and goes back
                // to the saved look when another row is chosen or on Back
                // (spec 4R, 4C *Race number*).
                if p.is_designer() {
                    match a {
                        Act::RowLeave | Act::Compare => return None,
                        Act::Row(_) if p.keypad || p.field_previewed() => return None,
                        Act::Back | Act::BackButton if p.keypad => {
                            p.restore_saved();
                            p.end_typing();
                            return None;
                        }
                        _ => {}
                    }
                }
                let moves = match a {
                    Act::Up | Act::Down | Act::RowLeave => true,
                    Act::Row(i) | Act::RowClick(i) | Act::RowStep(i, _) | Act::RowShow(i) => {
                        i != p.focus
                    }
                    _ => false,
                };
                if moves && p.is_designer() {
                    p.restore_saved();
                    p.end_typing();
                }
                // A press on the row whose value is previewed chooses it,
                // as Confirm; so does the on-screen OK.
                let press = match a {
                    Act::Confirm | Act::Action => on_field,
                    Act::RowClick(i) => i == p.focus && p.field_previewed(),
                    Act::NumberOk => {
                        let changed = p.on_number() && p.field_previewed();
                        if !changed {
                            p.end_typing();
                        }
                        changed
                    }
                    _ => false,
                };
                if press {
                    let number = draft.design.number;
                    let numbered = p.saved_look.is_some_and(|s| s.design.number != number);
                    p.saved_look = Some(draft);
                    p.end_typing();
                    self.caption = Some(if p.slot.is_kit() {
                        "Colour applied – free, looks only, and seen by everyone.".into()
                    } else if numbered && number == 0 {
                        "No race number any more.".into()
                    } else if numbered {
                        format!(
                            "Race number {number} – on your back and both hips, seen by everyone."
                        )
                    } else {
                        "Design applied – free, and seen by everyone.".into()
                    });
                    return self.line(super::designer::line(&draft));
                }
                match a {
                    Act::Left if on_field => {
                        p.step_design(-1);
                        return None;
                    }
                    Act::Right if on_field => {
                        p.step_design(1);
                        return None;
                    }
                    // ‹ › of a row step it, as ← / →.
                    Act::RowStep(i, d)
                        if i < p.rows.len() && matches!(p.rows[i].kind, Kind::Design(_)) =>
                    {
                        p.focus = i;
                        p.step_design(d);
                        return None;
                    }
                    Act::Digit(d) if p.on_number() => {
                        p.type_digit(d);
                        return None;
                    }
                    Act::Erase => {
                        p.erase_digit();
                        return None;
                    }
                    Act::NoNumber if p.on_number() => {
                        p.clear_number();
                        return None;
                    }
                    Act::Hold(h) if p.on_number() => {
                        p.hold_number(h);
                        return None;
                    }
                    // A click selects the row; it no longer steps its value
                    // (spec 4R: stepping is ← / → and ‹ ›, as a preview). On
                    // the race number it opens the on-screen keys.
                    Act::RowClick(i)
                        if i < p.rows.len() && matches!(p.rows[i].kind, Kind::Design(_)) =>
                    {
                        p.focus = i;
                        p.keypad = p.on_number() && !p.keypad;
                        return None;
                    }
                    _ => {}
                }
            }
            match a {
                // The tiles (spec 4B *Tiles*): the focus moves over the
                // grid; the stand bike previews the focused tile.
                Act::Up | Act::Down | Act::Left | Act::Right if p.tiles() => {
                    use ocw_client::part_tiles::Dir;
                    p.step_tiles(match a {
                        Act::Up => Dir::Up,
                        Act::Down => Dir::Down,
                        Act::Left => Dir::Left,
                        _ => Dir::Right,
                    });
                }
                Act::Up => p.step(-1),
                Act::Down => p.step(1),
                Act::Row(i) | Act::RowShow(i) if i < p.rows.len() => p.focus = i,
                Act::RowClick(i) if i < p.rows.len() => {
                    p.focus = i;
                    // A free choice's tile applies at once, as Confirm.
                    if let Some(f) = p.preview_free() {
                        return self.line(f.line());
                    }
                    if let Some(l) = p.pattern_line() {
                        self.caption =
                            Some("Jersey design applied – free, and seen by everyone.".into());
                        return self.line(l);
                    }
                    self.open_dialog(ctx);
                }
                Act::Confirm | Act::Action => {
                    // A free choice applies at once (no dialog, nothing to pay).
                    if let Some(f) = p.preview_free() {
                        return self.line(f.line());
                    }
                    if let Some(l) = p.pattern_line() {
                        self.caption =
                            Some("Jersey design applied – free, and seen by everyone.".into());
                        return self.line(l);
                    }
                    self.open_dialog(ctx)
                }
                Act::Compare => p.toggle_pin(),
                // The pointer left the tiles: the previews end and the
                // rider's own choice is shown again (spec 4R).
                Act::RowLeave => {
                    p.restore_saved();
                    if !p.on_swatches()
                        && let Some(i) = p.chosen_row(&ctx.look)
                    {
                        p.focus_tile(i);
                    }
                }
                Act::SlotPrev | Act::SlotNext if self.dressing() => {
                    let d = if a == Act::SlotNext { 1 } else { -1 };
                    self.dress.step(d);
                    if self.dress.slot() == MirrorSlot::TryOn {
                        self.dress.step(d);
                    }
                    self.open_mirror_picker(ctx);
                }
                Act::SlotPrev | Act::SlotNext => {
                    let n = ctx.anchors.len().max(1);
                    let d = if a == Act::SlotNext { 1 } else { n - 1 };
                    self.hotspot = (self.hotspot + d) % n;
                    self.open_picker(ctx);
                }
                Act::Orbit(d, _) if self.dressing() => self.dress.yaw += d.x,
                Act::Back | Act::BackButton => {
                    // Leaving the picker restores the equipped part (the
                    // look: what the rider wears).
                    self.picker = None;
                    if self.dressing() {
                        let v = self.dress_view();
                        self.go(v, l);
                    } else {
                        self.go(View::Stand, l);
                    }
                }
                _ => {}
            }
            return None;
        }
        match (self.view(), a) {
            // The character editor (spec 4C): Back goes to the room (the
            // general arm below; the user's iPhone, 2026-12-02: "i cannot
            // switch to the workshop from there, how should that work?").
            (View::TryOn, Act::Back | Act::BackButton) => {
                let v = self.dress_view();
                self.go(v, l);
            }
            (View::TryOn, Act::Orbit(d, _)) => self.dress.yaw += d.x,
            (View::TryOn, _) => {}
            (View::Dress { .. }, Act::Left | Act::Right | Act::Up | Act::Down) => {
                let dir = match a {
                    Act::Left => Dir::Left,
                    Act::Right => Dir::Right,
                    Act::Up => Dir::Up,
                    _ => Dir::Down,
                };
                // The body's markers and "‹ Workshop" at the left edge.
                let mut points = self.rider_points(ctx);
                points.push(Some(to_workshop_point(ctx.size)));
                let button = points.len() - 1;
                let from = if self.to_workshop_focus {
                    button
                } else {
                    self.dress.hotspot
                };
                match nav::next_in_direction(&points, from, dir) {
                    Some(i) if i == button => self.to_workshop_focus = true,
                    Some(i) => {
                        self.to_workshop_focus = false;
                        self.dress.focus(i);
                    }
                    None => {}
                }
            }
            (View::Dress { .. }, Act::SlotPrev) => self.dress.step(-1),
            (View::Dress { .. }, Act::SlotNext) => self.dress.step(1),
            (View::Dress { .. }, Act::Confirm) if self.to_workshop_focus => {
                self.go_station(Station::Overview, l);
            }
            (View::Dress { .. }, Act::Confirm) => self.dress_confirm(ctx),
            (View::Dress { .. }, Act::Point(at)) => {
                if let Some(i) = self.rider_hit(ctx, at) {
                    self.to_workshop_focus = false;
                    self.dress.focus(i);
                }
            }
            (View::Dress { .. }, Act::Activate(at)) => {
                if let Some(i) = self.rider_hit(ctx, at) {
                    self.dress.focus(i);
                    self.dress_confirm(ctx);
                } else if let Some(item) = self.station_at(ctx, at) {
                    // Another station seen behind the rider: fly there.
                    self.select_room(item, ctx);
                }
            }
            (View::Dress { .. }, Act::Orbit(d, _)) => self.dress.yaw += d.x,
            // Back: the room's overview, every station one tap away (spec
            // 4C *Back to the workshop*; before v8.09 the mirror's view).
            (View::Dress { .. }, Act::Back | Act::BackButton) => {
                self.go_station(Station::Overview, l);
            }
            (View::Dress { .. }, _) => {}
            (_, Act::BackButton) | (_, Act::Back) => match self.view() {
                View::Overview => return self.leave(None),
                View::Stand
                | View::Part(_)
                | View::Wall(_)
                | View::Bench
                | View::Mirror
                | View::Dress { .. }
                | View::TryOn
                | View::PhotoWall
                | View::Photo(_)
                | View::Home
                | View::Rooms
                | View::Planned => {
                    self.caption = None;
                    self.focus = self.stand;
                    self.zone = Zone::Stand;
                    self.go(View::Overview, l);
                }
            },
            // The stand view: hotspots and the orbit.
            (View::Stand, Act::Left | Act::Right | Act::Up | Act::Down) => {
                let dir = match a {
                    Act::Left => Dir::Left,
                    Act::Right => Dir::Right,
                    Act::Up => Dir::Up,
                    _ => Dir::Down,
                };
                // The parts' markers, "Dressing room ›" at the right edge
                // (the rightmost item) and the garage door's "Go Ride!"
                // at the top (the topmost).
                let mut points = self.hotspot_points(ctx);
                let (button, ride) = self.edge_buttons(ctx, &mut points);
                let from = match (button, ride) {
                    (Some(b), _) if self.to_dressing_focus => b,
                    (_, Some(r)) if self.go_ride_focus => r,
                    _ => self.hotspot,
                };
                let next = edges_next(&points, from, dir, button, ride);
                if let Some(i) = next
                    && !self.focus_edge(next, button, ride)
                {
                    self.hotspot = i;
                }
            }
            (View::Stand, Act::Confirm) if self.to_dressing_focus => self.to_dressing(l),
            (View::Stand, Act::Confirm) if self.go_ride_focus => return self.go_ride(),
            (View::Stand, Act::SlotPrev | Act::SlotNext) => {
                let n = ctx.anchors.len().max(1);
                let d = if a == Act::SlotNext { 1 } else { n - 1 };
                self.hotspot = (self.hotspot + d) % n;
            }
            (View::Stand, Act::Confirm) => self.open_picker(ctx),
            (View::Stand, Act::Point(at)) => {
                if let Some(i) = nav::hit(&self.hotspot_points(ctx), at, 0.0) {
                    self.to_dressing_focus = false;
                    self.go_ride_focus = false;
                    self.hotspot = i;
                }
            }
            (View::Stand, Act::Activate(at)) => {
                if let Some(i) = nav::hit(&self.hotspot_points(ctx), at, 0.0) {
                    self.hotspot = i;
                    self.open_picker(ctx);
                }
            }
            (View::Stand, Act::Orbit(d, dt)) => self.orbit.turn(d, dt),
            (View::Stand, Act::Zoom(z)) => self.orbit.zoom(z),
            // The room: the arrows, the left stick and the D-pad move the
            // focus to the nearest item that way (as the camera is turned
            // now), Enter / A selects it.
            (v, Act::Left | Act::Right | Act::Up | Act::Down) if turns_freely(v) => {
                let dir = match a {
                    Act::Left => Dir::Left,
                    Act::Right => Dir::Right,
                    Act::Up => Dir::Up,
                    _ => Dir::Down,
                };
                self.room_step(ctx, dir);
            }
            (v, Act::Confirm) if turns_freely(v) && self.to_dressing_focus => {
                self.to_dressing(l);
            }
            (v, Act::Confirm) if turns_freely(v) && self.go_ride_focus => return self.go_ride(),
            (v, Act::Confirm) if turns_freely(v) && self.room_sel.is_some() => {
                let item = self.room_sel.expect("checked");
                self.select_room(item, ctx);
            }
            (_, Act::Swipe(d)) if !matches!(self.view(), View::Stand | View::Part(_)) => {
                self.cycle(if d > 0 { -1 } else { 1 }, l)
            }
            (_, Act::Up) => {
                let z = match self.zone {
                    Zone::Wall | Zone::Stand => Zone::Wall,
                    Zone::Bench => Zone::Stand,
                    Zone::Mirror => Zone::Bench,
                };
                self.enter_zone(z, l);
            }
            (_, Act::Down) => {
                let z = match self.zone {
                    Zone::Wall => Zone::Stand,
                    Zone::Stand => Zone::Bench,
                    Zone::Bench | Zone::Mirror => Zone::Mirror,
                };
                self.enter_zone(z, l);
            }
            (View::Bench, Act::Confirm) => self.open_catalogue(false, ctx),
            (View::Overview | View::Wall(_), Act::Confirm) => {
                if self.plus {
                    self.open_catalogue(true, ctx);
                } else if self.focus == self.stand {
                    self.open_stand(l);
                } else {
                    self.start_swap(self.focus, l);
                }
            }
            (View::Mirror, Act::Confirm) => {
                self.caption = None;
                self.zone = Zone::Mirror;
                let v = self.dress_view();
                self.go(v, l);
            }
            (View::Overview | View::Wall(_) | View::Bench | View::Mirror, Act::Point(at)) => {
                if let Some(it) = self.room_item_at(ctx, at) {
                    self.room_sel = Some(it);
                    self.go_ride_focus = false;
                    match it {
                        RoomItem::Bike(i) => {
                            self.focus = i;
                            self.plus = false;
                        }
                        RoomItem::Plus => self.plus = true,
                        _ => {}
                    }
                }
            }
            (View::Overview | View::Wall(_) | View::Bench | View::Mirror, Act::Activate(at)) => {
                if let Some(it) = self.room_item_at(ctx, at) {
                    self.room_sel = Some(it);
                    self.select_room(it, ctx);
                }
            }
            _ => {}
        }
        None
    }

    /// A tab or a slot chosen in the dressing room: its picker (or *Try
    /// on the bike*).
    fn dress_open(&mut self, ctx: &Ctx) {
        self.caption = None;
        self.dress_confirm(ctx);
    }

    /// Confirm in the editor: the slot's picker, or *Try on the bike*.
    fn dress_confirm(&mut self, ctx: &Ctx) {
        if self.dress.slot() == MirrorSlot::TryOn {
            self.picker = None;
            self.go(View::TryOn, ctx.layout);
        } else {
            self.open_mirror_picker(ctx);
        }
    }

    fn plus_rect(&self, ctx: &Ctx) -> Option<Rect> {
        let h = ctx.layout.hooks.last()?;
        self.zone_rect(ctx, h.bike.0, Vec3::new(0.4, 0.6, 0.3))
    }

    fn open_dialog(&mut self, ctx: &Ctx) {
        let Some(bike) = self.stand_bike(ctx.garage) else {
            return;
        };
        let Some(p) = &mut self.picker else { return };
        let Some(row) = p.focused().cloned() else {
            return;
        };
        p.dialog = if p.bench.is_some() {
            bench::dialog(ctx.cat, ctx.garage, Some(bike), &row, ctx.balance)
        } else {
            picker::dialog(ctx.cat, ctx.garage, bike, p.slot, &row, ctx.balance)
        };
        // Nothing else is bought until the account has answered: a second
        // press would pay again for what is on its way.
        if ctx.waiting && p.dialog.as_ref().is_some_and(picker::Dialog::buys) {
            p.dialog = None;
            self.caption = Some("Your account has not answered yet.".into());
            return;
        }
        if p.dialog.is_none() && matches!(row.kind, Kind::Shop | Kind::Frameset | Kind::Build(_)) {
            self.caption = Some("Not enough hearts yet: they are earned by riding.".into());
        }
    }

    fn press_dialog(&mut self) -> Option<Out> {
        let p = self.picker.as_mut()?;
        let d = p.dialog.take()?;
        let line = d.buttons.get(d.focus)?.line.clone()?;
        self.line(line)
    }

    /// The parts' models and paint to show on the stand bike: what is on
    /// it, with the picker's focused row in its slot (the live preview).
    pub fn stand_look(&self, ctx: &Ctx) -> (Vec<String>, Option<Rgb>) {
        let Some(bike) = self.stand_bike(ctx.garage) else {
            return (Vec::new(), None);
        };
        let mut models: Vec<(Slot, String)> = Slot::ALL
            .into_iter()
            .filter_map(|s| {
                let p = ctx.garage.part_on(ctx.cat, bike, s)?;
                Some((s, p.model.clone()))
            })
            .collect();
        let mut paint = bike.paint();
        // The bench's rows are no preview on the stand bike (a frameset is
        // a new bike).
        if let Some(p) = self.picker.as_ref().filter(|p| p.bench.is_none()) {
            if let Some(c) = p.preview_paint() {
                paint = c;
            } else if let Some(part) = p.preview().and_then(|id| ctx.cat.get(id)) {
                models.retain(|(s, _)| *s != part.slot);
                models.push((part.slot, part.model.clone()));
            }
        }
        (models.into_iter().map(|(_, m)| m).collect(), paint)
    }
}

fn inside(r: Rect, at: Vec2) -> bool {
    at.x >= r.0.x && at.x <= r.1.x && at.y >= r.0.y && at.y <= r.1.y
}

/// The views a drag turns freely (the room's stations; the stand orbits,
/// a part's close-up and the dressing room keep theirs).
pub fn turns_freely(v: View) -> bool {
    matches!(
        v,
        View::Overview | View::Wall(_) | View::Bench | View::Mirror
    )
}

/// `eye` turned about `target` by `turn` (yaw about the vertical, pitch
/// about the horizontal across the view).
pub fn turned(eye: Vec3, target: Vec3, turn: Vec2) -> Vec3 {
    let off = eye - target;
    let yawed = bevy::math::Quat::from_rotation_y(turn.x) * off;
    let right = yawed.cross(Vec3::Y).normalize_or(Vec3::X);
    let pitched = bevy::math::Quat::from_axis_angle(right, -turn.y) * yawed;
    // Never over the top.
    let flat = Vec2::new(pitched.x, pitched.z).length();
    if flat < 0.05 * pitched.length() {
        return target + yawed;
    }
    target + pitched
}

/// `eye` looking at `target` kept inside the room (its walls, floor,
/// ceiling and the front wall, less [`ROOM_MARGIN`]): moved towards the
/// target along the line of sight (`Layout::keep_eye_inside`).
pub fn inside_room(eye: Vec3, target: Vec3, layout: &Layout) -> Vec3 {
    layout.keep_eye_inside(eye, target)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::workshop::designer::Field;
    use crate::workshop::wallet::Wallet;
    use ocw_core::ProfileId;

    pub(crate) struct World {
        pub wallet: Wallet,
        pub layout: Layout,
        pub anchors: Vec<(Slot, Vec3)>,
        pub spots: Vec<Vec3>,
    }

    impl World {
        pub fn new() -> Self {
            let mut wallet = Wallet::in_memory();
            wallet.now_unix = Some(1_794_000_000);
            wallet.garage("Ann", ProfileId::Road);
            let layout = ocw_assets::workshop::layout(ProfileId::ALL.len());
            // A ring of anchors around the stand bike's middle.
            let c = layout.stand_bike.0 + Vec3::Y * 0.55;
            let anchors = Slot::ALL
                .iter()
                .enumerate()
                .map(|(i, s)| {
                    let a = i as f32 / Slot::ALL.len() as f32 * std::f32::consts::TAU;
                    (*s, c + Vec3::new(a.cos() * 0.5, a.sin() * 0.3, 0.0))
                })
                .collect();
            let spots = layout.rider_hotspots(1.0).to_vec();
            Self {
                wallet,
                layout,
                anchors,
                spots,
            }
        }

        pub fn boxes(&self, w: &Workshop) -> Vec<[Vec3; 8]> {
            (0..w.bikes.len())
                .map(|i| {
                    let c = if i == w.stand {
                        self.layout.stand_bike.0 + Vec3::Y * 0.5
                    } else {
                        self.layout.hooks[i].bike.0
                    };
                    let h = Vec3::new(0.35, 0.45, 0.35);
                    std::array::from_fn(|k| {
                        c + h * Vec3::new(
                            if k & 1 == 0 { -1.0 } else { 1.0 },
                            if k & 2 == 0 { -1.0 } else { 1.0 },
                            if k & 4 == 0 { -1.0 } else { 1.0 },
                        )
                    })
                })
                .collect()
        }

        pub fn open(&self) -> Workshop {
            Workshop::open(self.wallet.get("Ann").unwrap(), &self.layout)
        }

        /// One frame: the actions, then 1/60 s.
        pub fn step(&self, w: &mut Workshop, acts: &[Act]) -> Vec<Out> {
            let boxes = self.boxes(w);
            let ctx = Ctx {
                cat: ocw_assets::shipped::catalogue(),
                garage: self.wallet.get("Ann").unwrap(),
                balance: self.wallet.balance("Ann"),
                waiting: false,
                layout: &self.layout,
                size: Vec2::new(1920.0, 1080.0),
                anchors: &self.anchors,
                boxes: &boxes,
                character: ocw_core::Character::default(),
                look: ocw_core::RiderLook::default(),
                rider_spots: &self.spots,
            };
            let mut out = w.update(acts, &ctx);
            out.extend(w.tick(1.0 / 60.0));
            out
        }

        /// Frames until the camera stopped (and a swap ended).
        pub fn settle(&self, w: &mut Workshop) -> Vec<Out> {
            let mut out = Vec::new();
            for _ in 0..120 {
                out.extend(self.step(w, &[]));
            }
            out
        }

        /// `f` with the frame's context.
        pub fn with_ctx<T>(&self, w: &Workshop, f: impl FnOnce(&Workshop, &Ctx) -> T) -> T {
            let boxes = self.boxes(w);
            let ctx = Ctx {
                cat: ocw_assets::shipped::catalogue(),
                garage: self.wallet.get("Ann").unwrap(),
                balance: self.wallet.balance("Ann"),
                waiting: false,
                layout: &self.layout,
                size: Vec2::new(1920.0, 1080.0),
                anchors: &self.anchors,
                boxes: &boxes,
                character: ocw_core::Character::default(),
                look: ocw_core::RiderLook::default(),
                rider_spots: &self.spots,
            };
            f(w, &ctx)
        }

        pub fn ctx_points(&self, w: &Workshop) -> (Vec<Option<Vec2>>, Vec<Option<Rect>>) {
            let boxes = self.boxes(w);
            let ctx = Ctx {
                cat: ocw_assets::shipped::catalogue(),
                garage: self.wallet.get("Ann").unwrap(),
                balance: self.wallet.balance("Ann"),
                waiting: false,
                layout: &self.layout,
                size: Vec2::new(1920.0, 1080.0),
                anchors: &self.anchors,
                boxes: &boxes,
                character: ocw_core::Character::default(),
                look: ocw_core::RiderLook::default(),
                rider_spots: &self.spots,
            };
            (w.hotspot_points(&ctx), w.bike_rects(&ctx))
        }
    }

    #[test]
    fn the_arrows_choose_the_rooms_items_and_swipes_cycle_the_bikes() {
        let world = World::new();
        let mut w = world.open();
        assert_eq!(w.bikes.len(), 7);
        world.step(&mut w, &[]);
        assert_eq!((w.stand, w.view()), (0, View::Overview));
        assert_eq!(
            w.room_sel,
            Some(RoomItem::Bike(0)),
            "the focus on the stand bike"
        );
        // Touch: a swipe to the left shows the next bike, to the right
        // the one before.
        world.step(&mut w, &[Act::Swipe(-1)]);
        assert_eq!((w.focus, w.view()), (1, View::Wall(1)));
        world.step(&mut w, &[Act::Swipe(1)]);
        assert_eq!(w.focus, 0);
        world.settle(&mut w);
        assert_eq!(w.view(), View::Overview);
        // The arrows only move the focus (the user, 2026-12-01).
        world.step(&mut w, &[Act::Right]);
        assert_eq!(w.view(), View::Overview);
        world.step(&mut w, &[Act::Up]);
        assert_eq!(w.view(), View::Overview);
        assert_ne!(w.room_sel, Some(RoomItem::Bike(0)), "moved");
    }

    /// Regression (signed in with the scene open): the garage lists the same
    /// bikes in another order. The hooks stay, and so does the chosen part.
    #[test]
    fn the_same_bikes_in_another_order_keep_the_chosen_part() {
        let world = World::new();
        let mut w = world.open();
        let hooks = w.bikes.clone();
        assert!(hooks.len() > 1);
        w.hotspot = 1;
        let mut g = world.wallet.get("Ann").unwrap().clone();
        g.bikes.reverse();
        w.sync_bikes(&g);
        assert_eq!((w.bikes.as_slice(), w.hotspot), (hooks.as_slice(), 1));
    }

    #[test]
    fn confirm_swaps_a_wall_bike_onto_the_stand() {
        let world = World::new();
        let mut w = world.open();
        w.room_sel = Some(RoomItem::Bike(2));
        world.step(&mut w, &[Act::Confirm]);
        assert_eq!((w.focus, w.view()), (2, View::Wall(2)), "flown to it");
        world.settle(&mut w);
        let out = world.step(&mut w, &[Act::Confirm]);
        assert!(out.is_empty());
        let s = w.swap.expect("swapping");
        assert_eq!((s.from, s.to), (0, 2));
        // Input waits during the swap.
        world.step(&mut w, &[Act::Right, Act::Back]);
        assert!(w.swap.is_some());
        let out = world.settle(&mut w);
        assert_eq!(out, vec![Out::Line(format!("bikes.select {}", w.bikes[2]))]);
        assert_eq!((w.stand, w.focus, w.view()), (2, 2, View::Overview));
        // Now the old stand bike is on the wall.
        let order = w.cycle_order();
        assert_eq!(order[0], 2);
        assert!(order.contains(&0));
        // Confirm on the stand bike (the focus there): the stand view.
        world.step(&mut w, &[]);
        assert_eq!(w.room_sel, Some(RoomItem::Bike(2)));
        world.step(&mut w, &[Act::Confirm]);
        assert_eq!(w.view(), View::Stand);
    }

    #[test]
    fn zones_up_and_down_and_back_out() {
        let world = World::new();
        let mut w = world.open();
        world.settle(&mut w);
        // The bench chosen: flown there, its caption.
        w.room_sel = Some(RoomItem::Bench);
        world.step(&mut w, &[Act::Confirm]);
        assert_eq!((w.zone, w.view()), (Zone::Bench, View::Bench));
        assert!(w.caption.as_deref().unwrap().contains("bench"));
        world.settle(&mut w);
        w.room_sel = Some(RoomItem::Mirror);
        world.step(&mut w, &[Act::Confirm]);
        assert_eq!((w.zone, w.view()), (Zone::Mirror, View::Mirror));
        world.settle(&mut w);
        // Confirm at the mirror (the focus there): the character editor.
        let out = world.step(&mut w, &[Act::Confirm]);
        assert!(out.is_empty());
        assert_eq!(
            w.view(),
            View::Dress {
                front: false,
                face: false,
                part: None,
            }
        );
        // Back from the dressing room: the room (spec 4C *Back to the
        // workshop*: the stations one tap away); Back there: leave.
        world.step(&mut w, &[Act::Back]);
        assert_eq!(w.view(), View::Overview);
        let out = world.step(&mut w, &[Act::Back]);
        assert_eq!(
            out,
            vec![Out::Leave {
                apply: false,
                then: None
            }]
        );
    }

    /// The face close-up at the mirror (spec §14 Phase 4, 4N): a picker
    /// of a head slot (helmet, glasses, hair, beard, age …, and the skin)
    /// frames the head, the body's and the kit's below the head frame the
    /// whole rider; closing the picker goes back to the whole rider.
    #[test]
    fn head_pickers_frame_the_face_in_the_mirror() {
        let world = World::new();
        let mut w = world.open();
        world.step(&mut w, &[Act::Station(4)]);
        world.step(&mut w, &[Act::Confirm]);
        world.settle(&mut w);
        for slot in MirrorSlot::ALL.iter() {
            if *slot == MirrorSlot::TryOn {
                continue;
            }
            assert!(w.dress.set(None, *slot), "{slot:?}");
            // The helmet off for the hair, the face and the glasses, on for
            // the helmet's and the cap's own pickers and the rest (Q28).
            let bare = matches!(
                slot,
                MirrorSlot::Char(
                    picker::CharSlot::Glasses
                        | picker::CharSlot::GlassesFrame
                        | picker::CharSlot::Hair
                        | picker::CharSlot::HairColour
                        | picker::CharSlot::Greying
                        | picker::CharSlot::Hairline
                        | picker::CharSlot::Moustache
                        | picker::CharSlot::Beard
                        | picker::CharSlot::FacialHairColour
                        | picker::CharSlot::Face
                        | picker::CharSlot::Eyes
                        | picker::CharSlot::Age
                        | picker::CharSlot::Skin
                        | picker::CharSlot::FaceSlider
                        | picker::CharSlot::Lips
                        | picker::CharSlot::Eyeliner
                        | picker::CharSlot::Fringe
                        | picker::CharSlot::HairTie
                ) | MirrorSlot::Kit(Slot::Lens)
            );
            assert_eq!(w.helmet_off(), bare, "{slot:?}");
            world.step(&mut w, &[Act::Confirm]);
            assert!(w.picker.is_some(), "{slot:?}");
            assert_eq!(w.helmet_off(), bare, "{slot:?} picker");
            let face = matches!(
                slot,
                MirrorSlot::Kit(Slot::Helmet | Slot::Cap | Slot::Lens)
                    | MirrorSlot::Char(
                        picker::CharSlot::Glasses
                            | picker::CharSlot::GlassesFrame
                            | picker::CharSlot::Hair
                            | picker::CharSlot::HairColour
                            | picker::CharSlot::Greying
                            | picker::CharSlot::Hairline
                            | picker::CharSlot::Moustache
                            | picker::CharSlot::Beard
                            | picker::CharSlot::FacialHairColour
                            | picker::CharSlot::Face
                            | picker::CharSlot::Eyes
                            | picker::CharSlot::Age
                            | picker::CharSlot::Skin
                            | picker::CharSlot::FaceSlider
                            | picker::CharSlot::Lips
                            | picker::CharSlot::Eyeliner
                            | picker::CharSlot::Fringe
                            | picker::CharSlot::HairTie
                    )
            );
            assert!(
                matches!(w.view(), View::Dress { front: false, face: f, .. } if f == face),
                "{slot:?}"
            );
            world.settle(&mut w);
            let pose = w.pose(&world.layout);
            if face {
                assert!(
                    pose.fov < crate::workshop::camera::FOV_Y,
                    "{slot:?}: closer"
                );
            }
            // Back closes the picker: the whole rider again.
            world.step(&mut w, &[Act::Back]);
            assert!(w.picker.is_none(), "{slot:?}");
            assert_eq!(
                w.view(),
                View::Dress {
                    front: false,
                    face: false,
                    part: None,
                },
                "{slot:?}"
            );
            world.settle(&mut w);
        }
    }

    /// The dressing room's body and tabs (4C *Dressing room*, v7.96; the
    /// user, 2026-12-01: "link that all onto the torso in the dressing
    /// room"): a click or a tap anywhere on a part of the rider opens its
    /// choices – the torso the jerseys with their colour, the legs the
    /// shorts, the feet the socks with their colour, the face the glasses
    /// with their lenses – also while a picker is open; hovering marks the
    /// part; a click under the open panel is the panel's; the tabs (a
    /// click, Tab / LT / RT) and their slots open the rest, the Character
    /// tab the whole editor; LB / RB walk on through the tabs.
    #[test]
    fn a_click_on_the_body_opens_its_choices_and_the_tabs_the_rest() {
        let world = World::new();
        let mut w = world.open();
        world.step(&mut w, &[Act::Station(4)]);
        world.step(&mut w, &[Act::Confirm]);
        world.settle(&mut w);
        assert!(matches!(w.view(), View::Dress { .. }));
        assert_eq!(w.dress.section(), Section::Torso, "the torso's tab first");
        let at = |w: &Workshop, r: Region| {
            let i = Region::ALL.iter().position(|x| *x == r).unwrap();
            world.with_ctx(w, |w, ctx| w.rider_points(ctx))[i].expect("on the screen")
        };
        let slot_of = |w: &Workshop| w.picker.as_ref().map(|p| (p.slot, p.character));
        // The torso, a little off its marker (the chest, not the dot).
        let torso = at(&w, Region::Torso) + Vec2::new(18.0, 30.0);
        world.step(&mut w, &[Act::Activate(torso)]);
        let p = w.picker.as_ref().expect("the jerseys");
        assert_eq!((p.slot, p.character), (Slot::Jersey, None));
        assert_eq!(p.swatches.as_ref().map(|s| s.field), Some(Field::First));
        world.settle(&mut w);
        // Hover on the legs marks them; a click opens the shorts.
        let legs = at(&w, Region::Legs);
        world.step(&mut w, &[Act::Point(legs)]);
        assert_eq!(Region::ALL[w.dress.hotspot], Region::Legs);
        assert_eq!(slot_of(&w), Some((Slot::Jersey, None)), "hover only marks");
        world.step(&mut w, &[Act::Activate(legs)]);
        assert_eq!(slot_of(&w), Some((Slot::Shorts, None)));
        world.settle(&mut w);
        // The socks' button: the socks and their colour.
        let feet = at(&w, Region::Socks);
        world.step(&mut w, &[Act::Activate(feet)]);
        let p = w.picker.as_ref().unwrap();
        assert_eq!(p.slot, Slot::Socks);
        assert_eq!(p.swatches.as_ref().map(|s| s.field), Some(Field::Socks));
        world.settle(&mut w);
        // A click under the panel (right) is not the body's.
        world.step(&mut w, &[Act::Activate(Vec2::new(1700.0, 600.0))]);
        assert_eq!(slot_of(&w), Some((Slot::Socks, None)));
        // The face: the glasses with their lenses (the camera on the head).
        let face = at(&w, Region::Glasses);
        world.step(&mut w, &[Act::Activate(face)]);
        let p = w.picker.as_ref().unwrap();
        assert_eq!(p.character, Some(picker::CharSlot::Glasses));
        assert_eq!(p.swatches.as_ref().map(|s| s.field), Some(Field::Lens));
        assert_eq!(w.dress.section(), Section::Face);
        world.settle(&mut w);
        assert!(matches!(w.view(), View::Dress { face: true, .. }));
        // A lens on the colour row: live on the rider, Confirm applies.
        world.step(&mut w, &[Act::Swatch(6)]);
        let lens = world.with_ctx(&w, |w, ctx| w.rider_look(ctx).0.lens);
        assert_eq!(lens, Some(ocw_core::character::LENSES[5].1), "live");
        let out = world.step(&mut w, &[Act::Confirm]);
        assert_eq!(out, vec![Out::Line("character --lens mirror-blue".into())]);
        // The tabs: the Character tab is the whole editor.
        world.step(&mut w, &[Act::Section(0)]);
        assert_eq!(w.dress.section(), Section::Character);
        assert_eq!(
            w.picker.as_ref().unwrap().character,
            Some(picker::CharSlot::Body)
        );
        for (i, s) in Section::Character.slots().iter().enumerate() {
            world.step(&mut w, &[Act::Tab(i)]);
            // (The self-tinting lens is bought: a kit slot, last.)
            if *s == MirrorSlot::Kit(Slot::Lens) {
                assert_eq!(w.picker.as_ref().unwrap().slot, Slot::Lens);
                continue;
            }
            let MirrorSlot::Char(c) = s else {
                panic!("{s:?}")
            };
            assert_eq!(w.picker.as_ref().unwrap().character, Some(*c), "{s:?}");
        }
        // Tab (keyboard) / RT (pad): the next tab, its first slot open.
        world.step(&mut w, &[Act::SectionNext]);
        assert_eq!(w.dress.section(), Section::Head);
        assert_eq!(slot_of(&w), Some((Slot::Helmet, None)));
        world.step(&mut w, &[Act::SectionPrev, Act::SectionPrev]);
        assert_eq!(w.dress.section(), Section::Feet, "past Try on");
        // The torso's second slot: the jersey designs with the newk.it kit.
        let torso = Section::ALL
            .iter()
            .position(|s| *s == Section::Torso)
            .unwrap();
        world.step(&mut w, &[Act::Section(torso), Act::Tab(1)]);
        let p = w.picker.as_ref().unwrap();
        assert!(p.is_patterns());
        let newkit = p
            .rows
            .iter()
            .position(|r| r.kind == Kind::Pattern(ocw_core::KitPattern::Newkit))
            .unwrap();
        world.step(&mut w, &[Act::Row(newkit)]);
        let shown = w.design_preview().unwrap();
        assert_eq!(shown.pattern, ocw_core::KitPattern::Newkit, "live");
        let out = world.step(&mut w, &[Act::RowClick(newkit)]);
        assert!(
            matches!(&out[..], [Out::Line(l)] if l.starts_with("kit.design --pattern newkit")),
            "{out:?}"
        );
        // LB / RB walk on into the next tab.
        let n = Section::Torso.slots().len();
        world.step(&mut w, &[Act::Tab(n - 1), Act::SlotNext]);
        assert_eq!(w.dress.section(), Section::Hands);
        assert_eq!(slot_of(&w), Some((Slot::Gloves, None)));
        // Back closes the picker; the tabs stay.
        world.step(&mut w, &[Act::Back]);
        assert!(w.picker.is_none());
        assert!(matches!(w.view(), View::Dress { .. }));
    }

    #[test]
    fn changes_apply_only_when_leaving() {
        let world = World::new();
        let mut w = world.open();
        // Nothing changed: leaving applies nothing.
        assert_eq!(
            world.step(&mut w, &[Act::Back]),
            vec![Out::Leave {
                apply: false,
                then: None
            }]
        );
        let mut w = world.open();
        // Bike 1 chosen: flown to it on the wall, Confirm again swaps it.
        w.room_sel = Some(RoomItem::Bike(1));
        world.step(&mut w, &[Act::Confirm]);
        world.settle(&mut w);
        world.step(&mut w, &[Act::Confirm]);
        let out = world.settle(&mut w);
        // The swap only selects the bike in the garage: no BikeChange yet.
        assert!(
            out.iter()
                .all(|o| matches!(o, Out::Line(l) if l.starts_with("bikes.select")))
        );
        assert_eq!(
            world.step(&mut w, &[Act::Back]),
            vec![Out::Leave {
                apply: true,
                then: None
            }]
        );
    }

    /// The markers stay on their parts while the camera turns and zooms
    /// (the user's iPhone, 2026-12-01: the dots scattered in the air):
    /// the renderer places each dot from this frame's view, and the UI
    /// position at the phone's `UiScale` (0.75) and a safe area lands on
    /// the anchor's window position – the very point the tap is tested
    /// against.
    #[test]
    fn markers_stay_on_their_anchors_when_the_camera_turns() {
        use ocw_render::workshop::{WorkshopView, ui_to_window, view_to_window, window_to_ui};
        let world = World::new();
        let mut w = world.open();
        world.step(&mut w, &[Act::Confirm]);
        world.settle(&mut w);
        assert_eq!(w.view(), View::Stand);
        let size = Vec2::new(1920.0, 1080.0);
        for turn in 0..8 {
            world.step(
                &mut w,
                &[
                    Act::Orbit(Vec2::new(0.35, 0.04), 0.0),
                    Act::Zoom(0.3 * (turn % 3) as f32 - 0.3),
                ],
            );
            let pose = w.pose(&world.layout);
            let view = WorkshopView {
                open: true,
                eye: pose.eye,
                target: pose.target,
                fov_y: pose.fov,
                ..Default::default()
            };
            // The anchors' own points (the drawn dots are these, moved
            // apart where they overlap: 4B *Markers apart*).
            let hit = world.with_ctx(&w, |w, ctx| w.hotspot_anchor_points(ctx));
            let (drawn_dots, _) = world.ctx_points(&w);
            assert_eq!(drawn_dots, spread_on_window(hit.clone(), size));
            let mut shown = 0;
            for (i, (_, anchor)) in world.anchors.iter().enumerate() {
                let drawn = view_to_window(&view, size, *anchor);
                if let Some(d) = drawn {
                    shown += 1;
                    let h = hit[i].expect("in front");
                    assert!(d.distance(h) < 0.5, "turn {turn}, marker {i}: {d} vs {h}");
                    // On a phone: UI px over UiScale 0.75 with a notch.
                    let off = Vec2::new(0.0, 47.0);
                    let ui = window_to_ui(d, off, 0.75);
                    assert!(ui_to_window(ui, off, 0.75).distance(h) < 0.5);
                    // The old placement (UI px = window px) was off by a
                    // quarter of the distance from the corner.
                    assert!((ui * 0.75 + off).distance(h) < 0.5);
                }
            }
            assert!(
                shown > world.anchors.len() / 2,
                "turn {turn}: most are seen"
            );
        }
        // Behind the camera or off the window: not drawn.
        let pose = w.pose(&world.layout);
        let view = WorkshopView {
            open: true,
            eye: pose.eye,
            target: pose.target,
            fov_y: pose.fov,
            ..Default::default()
        };
        let behind = pose.eye + (pose.eye - pose.target);
        assert_eq!(view_to_window(&view, size, behind), None);
    }

    /// The dressing room is a station of the room (the user's iPhone,
    /// 2026-12-02: "i cannot switch to the workshop from there, how should
    /// that work?"): with the page's Back (`?open=mirror`) a tap beside the
    /// rider goes back to the room – the bike wall, the stand and the bench
    /// one tap away – and never further; a tap on another station seen
    /// behind the rider flies there; the markers still open their items.
    #[test]
    fn the_dressing_room_goes_back_to_the_room() {
        let world = World::new();
        let mut w = world.open();
        w.page_back = true;
        let to_dress = |w: &mut Workshop| {
            w.room_sel = Some(RoomItem::Mirror);
            world.step(w, &[Act::Confirm]);
            world.settle(w);
            world.step(w, &[Act::Confirm]);
            world.settle(w);
            assert!(matches!(w.view(), View::Dress { .. }));
        };
        to_dress(&mut w);
        // A marker opens its picker; a tap beside closes it, still dressing.
        let pts = world.with_ctx(&w, |w, ctx| w.rider_points(ctx));
        world.step(&mut w, &[Act::Activate(pts[2].unwrap())]);
        world.settle(&mut w);
        assert!(w.picker.is_some());
        let beside = world.with_ctx(&w, |w, ctx| {
            let size = ctx.size;
            [
                Vec2::new(8.0, 8.0),
                Vec2::new(size.x - 8.0, 8.0),
                Vec2::new(8.0, size.y * 0.45),
            ]
            .into_iter()
            .find(|p| w.beside(ctx, *p))
        });
        let beside = beside.expect("a point beside the body");
        world.step(&mut w, &[Act::Activate(beside)]);
        world.settle(&mut w);
        assert!(w.picker.is_none());
        assert!(matches!(w.view(), View::Dress { .. }));
        // Beside again (no picker): the room, never out of it.
        let beside = world.with_ctx(&w, |w, ctx| {
            (0..40)
                .flat_map(|i| (0..20).map(move |j| (i, j)))
                .map(|(i, j)| Vec2::new(ctx.size.x * i as f32 / 40.0, ctx.size.y * j as f32 / 20.0))
                .find(|p| w.beside(ctx, *p))
        });
        world.step(&mut w, &[Act::Activate(beside.expect("beside"))]);
        world.settle(&mut w);
        assert_eq!(w.view(), View::Overview);
        assert!(world.step(&mut w, &[Act::Back]).is_empty());
        assert_eq!(w.view(), View::Overview);
        // Esc (Back) from the dressing room: the room as well.
        to_dress(&mut w);
        assert!(world.step(&mut w, &[Act::Back]).is_empty());
        world.settle(&mut w);
        assert_eq!(w.view(), View::Overview);
        // Another station seen behind the rider: a tap flies there.
        to_dress(&mut w);
        let seen = world.with_ctx(&w, |w, ctx| {
            w.room_items(ctx)
                .into_iter()
                .filter(|(it, _)| *it != RoomItem::Mirror)
                .filter_map(|(it, at)| at.map(|at| (it, at)))
                .find(|(_, at)| w.rider_hit(ctx, *at).is_none() && w.station_at(ctx, *at).is_some())
        });
        if let Some((_, at)) = seen {
            world.step(&mut w, &[Act::Activate(at)]);
            world.settle(&mut w);
            assert!(!matches!(w.view(), View::Dress { .. }), "{:?}", w.view());
        }
    }

    /// The page has the way back (`?open=`, the user 2026-12-01): Back
    /// never leaves the workshop, a tap beside everything goes back a step,
    /// a tap on a marker still opens it.
    #[test]
    fn with_the_page_back_a_tap_beside_goes_back_and_nothing_leaves() {
        let world = World::new();
        let mut w = world.open();
        w.page_back = true;
        // The room: Back does not leave (no ride behind it).
        assert!(world.step(&mut w, &[Act::Back, Act::BackButton]).is_empty());
        assert_eq!(w.view(), View::Overview);
        world.step(&mut w, &[Act::Confirm]);
        world.settle(&mut w);
        assert_eq!(w.view(), View::Stand);
        // A tap on a marker opens its picker.
        let (pts, _) = world.ctx_points(&w);
        world.step(&mut w, &[Act::Activate(pts[2].unwrap())]);
        assert!(w.picker.is_some());
        world.settle(&mut w);
        // A tap beside the panel and the bike: the picker closes …
        world.step(&mut w, &[Act::Activate(Vec2::new(30.0, 1000.0))]);
        assert!(w.picker.is_none());
        world.settle(&mut w);
        assert_eq!(w.view(), View::Stand);
        // … a tap on the stand bike (not a marker) stays …
        let (pts, rects) = world.ctx_points(&w);
        let (a, b) = rects[w.stand].unwrap();
        let on_bike = (a + b) / 2.0;
        if nav::hit(&pts, on_bike, 0.0).is_none() {
            world.step(&mut w, &[Act::Activate(on_bike)]);
            assert_eq!(w.view(), View::Stand);
        }
        // … and one beside it goes back to the room, never further.
        world.step(&mut w, &[Act::Activate(Vec2::new(30.0, 1000.0))]);
        world.settle(&mut w);
        assert_eq!(w.view(), View::Overview);
        assert!(world.step(&mut w, &[Act::Back]).is_empty());
        // Without the page's Back the room's Back leaves.
        w.page_back = false;
        assert!(!world.step(&mut w, &[Act::Back]).is_empty());
    }

    /// Pinch in the room and the dressing room (the user, 2026-12-01:
    /// "touch gestures: implement pinch and zoom"): the eye comes closer
    /// within [`ROOM_ZOOM`]; another view starts unzoomed.
    #[test]
    fn a_pinch_zooms_the_room_within_its_limits() {
        let world = World::new();
        let mut w = world.open();
        world.settle(&mut w);
        let d0 = {
            let p = w.pose(&world.layout);
            p.eye.distance(p.target)
        };
        world.step(&mut w, &[Act::Zoom(2.0)]);
        let p = w.pose(&world.layout);
        assert!((p.eye.distance(p.target) - d0 * 0.88f32.powi(2)).abs() < 1e-3);
        world.step(&mut w, &[Act::Zoom(100.0)]);
        assert_eq!(w.room_zoom, ROOM_ZOOM.0);
        world.step(&mut w, &[Act::Zoom(-100.0)]);
        assert_eq!(w.room_zoom, ROOM_ZOOM.1);
        world.step(&mut w, &[Act::ResetView]);
        assert_eq!(w.room_zoom, 1.0);
        // The dressing room zooms too; going on starts at 1.
        world.step(&mut w, &[Act::Zoom(1.0)]);
        world.step(&mut w, &[Act::Confirm]);
        assert_eq!(w.room_zoom, 1.0, "another view starts unzoomed");
    }

    /// Navigation (the user, 2026-12-01: "with touch gestures we can
    /// swirl around the camera. clicking then on something makes the
    /// camera fly there"): a drag turns the room view, the eye stays in
    /// the room; a tap on the bench, the mirror, the stand bike or a hung
    /// bike flies there, with the station's name on arrival.
    #[test]
    fn a_drag_turns_the_room_and_a_tap_flies_to_the_station() {
        let world = World::new();
        let mut w = world.open();
        world.settle(&mut w);
        let before = w.pose(&world.layout);
        world.step(&mut w, &[Act::Orbit(Vec2::new(0.6, 0.2), 0.0)]);
        let turned = w.pose(&world.layout);
        assert!(turned.eye.distance(before.eye) > 0.3, "the drag turned it");
        assert_eq!(turned.target, before.target, "around what it looks at");
        // A lot of turning: the eye never leaves the room.
        let (lo, hi) = world.layout.bounds;
        for _ in 0..40 {
            world.step(&mut w, &[Act::Orbit(Vec2::new(0.4, 0.3), 0.0)]);
            let e = w.pose(&world.layout).eye;
            assert!(
                e.cmpge(lo + Vec3::splat(ROOM_MARGIN - 1e-3)).all()
                    && e.cmple(hi - Vec3::splat(ROOM_MARGIN - 1e-3)).all(),
                "{e}"
            );
        }
        // A tap on the bench flies there.
        let bench = world.with_ctx(&w, |w, ctx| {
            Workshop::room_item_pos(ctx, RoomItem::Bench)
                .and_then(|p| w.pose(ctx.layout).to_screen(ctx.size, p))
        });
        if let Some(at) = bench {
            world.step(&mut w, &[Act::Activate(at)]);
            assert_eq!(w.view(), View::Bench, "flying to the bench");
            assert!(w.cam.moving());
            let mut frames = 0;
            while w.cam.moving() {
                world.step(&mut w, &[]);
                frames += 1;
            }
            assert!((40..=50).contains(&frames), "about 0.75 s: {frames}");
            assert_eq!(w.room_turn, Vec2::ZERO, "the station's own view");
            world.step(&mut w, &[]);
            assert_eq!(w.arrived.map(|a| a.0), Some("Bench"), "its name shows");
            for _ in 0..70 {
                world.step(&mut w, &[]);
            }
            assert_eq!(w.arrived, None, "for about a second");
        }
        // The station scripts: the mirror, the stand.
        world.step(&mut w, &[Act::Station(4)]);
        world.settle(&mut w);
        assert_eq!(w.view(), View::Mirror);
        world.step(&mut w, &[Act::Station(2)]);
        world.settle(&mut w);
        assert_eq!(w.view(), View::Stand);
    }

    /// The keys and the pad (the user, 2026-12-01: "selecting the focused
    /// items by navigating with cursor keys or left gamepad stick"): the
    /// focus starts nearest the middle, the arrows move it to the nearest
    /// item that way – also after the camera turned –, Enter flies there.
    #[test]
    fn the_arrows_move_the_focus_and_enter_flies_there() {
        let world = World::new();
        let mut w = world.open();
        world.settle(&mut w);
        assert!(w.room_sel.is_some(), "a focus once the camera stopped");
        let items = |w: &Workshop| world.with_ctx(w, |w, ctx| w.room_items(ctx));
        let at = |w: &Workshop, it: RoomItem| {
            items(w)
                .into_iter()
                .find(|(i, _)| *i == it)
                .and_then(|(_, p)| p)
                .unwrap()
        };
        let start = w.room_sel.unwrap();
        world.step(&mut w, &[Act::Right]);
        let right = w.room_sel.unwrap();
        assert_ne!(right, start);
        assert!(
            at(&w, right).x > at(&w, start).x,
            "to the right on the window"
        );
        // Turned: the directions follow the picture.
        world.step(&mut w, &[Act::Orbit(Vec2::new(0.5, 0.0), 0.0)]);
        let from = w.room_sel.unwrap();
        world.step(&mut w, &[Act::Left]);
        let to = w.room_sel.unwrap();
        if to != from {
            assert!(at(&w, to).x < at(&w, from).x, "to the left as seen now");
        }
        // Enter on the bench flies there; Enter again opens the catalogue.
        w.room_sel = Some(RoomItem::Bench);
        world.step(&mut w, &[Act::Confirm]);
        world.settle(&mut w);
        assert_eq!(w.view(), View::Bench);
        assert_eq!(w.room_sel, Some(RoomItem::Bench), "the bench in the middle");
        world.step(&mut w, &[Act::Confirm]);
        assert!(
            w.picker.as_ref().is_some_and(|p| p.bench.is_some()),
            "the catalogue"
        );
        // Back: the bench's view again.
        world.step(&mut w, &[Act::Back]);
        assert!(w.picker.is_none());
        // Enter on a hung bike flies to it on the wall; Enter again swaps.
        world.step(&mut w, &[Act::Station(0)]);
        world.settle(&mut w);
        let hung = (0..w.bikes.len()).find(|i| *i != w.stand);
        if let Some(i) = hung {
            w.room_sel = Some(RoomItem::Bike(i));
            world.step(&mut w, &[Act::Confirm]);
            assert_eq!(w.view(), View::Wall(i));
            world.settle(&mut w);
            world.step(&mut w, &[Act::Confirm]);
            assert!(w.swap.is_some(), "onto the stand");
        }
    }

    /// 4P W-P1 (the black wall): for every view – the stations, every
    /// hook, every part's close-up, the dressing room's views and
    /// close-ups, *Try on* – and the orbit sampled over yaw (every 15°),
    /// pitch and distance, the eye is at least 0.3 m inside the walls, the
    /// floor, the ceiling and the front wall; the orbit at its widest and
    /// highest is shortened under the ceiling and a drag keeps turning
    /// without a jump.
    #[test]
    fn every_view_and_the_orbit_keep_the_eye_inside_the_room() {
        use crate::workshop::camera::{CameraMachine, MAX_DIST, MAX_PITCH, MIN_DIST, MIN_PITCH};
        let world = World::new();
        let mut w = world.open();
        let (lo, hi) = world.layout.camera_box();
        let tol = Vec3::splat(1e-3);
        let inside = |e: Vec3| e.cmpge(lo - tol).all() && e.cmple(hi + tol).all();
        let mut views = vec![
            View::Overview,
            View::Stand,
            View::Bench,
            View::Mirror,
            View::TryOn,
        ];
        views.extend((0..world.layout.hooks.len()).map(View::Wall));
        views.extend(world.anchors.iter().map(|(_, a)| View::Part(*a)));
        for front in [false, true] {
            for face in [false, true] {
                views.push(View::Dress {
                    front,
                    face,
                    part: None,
                });
            }
            for i in 0..4 {
                views.push(View::Dress {
                    front,
                    face: false,
                    part: Some(i),
                });
            }
        }
        for v in views {
            for yaw in 0..24 {
                for pitch in [MIN_PITCH, 0.0, 0.6, MAX_PITCH] {
                    for dist in [MIN_DIST, 1.9, MAX_DIST] {
                        w.orbit.yaw = yaw as f32 * std::f32::consts::PI / 12.0;
                        w.orbit.pitch = pitch;
                        w.orbit.dist = dist;
                        w.cam = CameraMachine::new(v, w.pose(&world.layout));
                        let e = w.pose(&world.layout).eye;
                        assert!(inside(e), "{v:?} yaw {yaw} pitch {pitch} dist {dist}: {e}");
                    }
                }
            }
        }
        // The orbit at 4 m and 70°: under the ceiling, shortened (closer
        // than 4 m) – and turning it by small steps moves the eye by
        // small steps all the way round (no jump at the clamp).
        w.cam = CameraMachine::new(View::Stand, w.pose(&world.layout));
        w.orbit.dist = MAX_DIST;
        w.orbit.pitch = MAX_PITCH;
        let p = w.pose(&world.layout);
        assert!(p.eye.y <= hi.y + 1e-3, "{}", p.eye);
        assert!(p.eye.distance(p.target) < MAX_DIST - 1.0);
        for pitch in [MAX_PITCH, 0.3, 0.0] {
            w.orbit.pitch = pitch;
            w.orbit.yaw = 0.0;
            let mut last = w.pose(&world.layout).eye;
            for _ in 0..700 {
                world.step(&mut w, &[Act::Orbit(Vec2::new(0.01, 0.0), 0.0)]);
                let e = w.pose(&world.layout).eye;
                assert!(inside(e), "{e}");
                assert!(e.distance(last) < 0.12, "a jump at {pitch}: {last} → {e}");
                last = e;
            }
        }
        // Turned round (yaw 180°): the eye looks at the front wall from
        // inside the room.
        w.orbit.yaw = std::f32::consts::PI;
        w.orbit.pitch = 0.18;
        w.orbit.dist = MAX_DIST;
        let p = w.pose(&world.layout);
        assert!(p.eye.z < p.target.z && inside(p.eye), "{}", p.eye);
    }

    /// 4P W-P1, the user's view: the *Stand* view turned round (yaw 180°
    /// and about it, near and far, low and high) – every pixel of a 64 × 36
    /// grid over the window sees a surface of the room's shell (the floor,
    /// the walls, the ceiling, the front wall with its doors), so no pixel
    /// shows the camera's clear colour (#1F1C1A, the black wall). A ray cast
    /// through the room the renderer draws (`room_merged`), as the GPU
    /// would rasterise it; the real renderer's picture is checked by the
    /// screenshot run (`scripts/workshop-front-check.py`).
    #[test]
    fn the_stand_view_turned_round_shows_no_clear_colour() {
        use crate::workshop::camera::{CameraMachine, MAX_DIST};
        let world = World::new();
        let mut w = world.open();
        let room = ocw_assets::workshop::room_merged(&world.layout);
        let mut shell: Vec<[Vec3; 3]> = Vec::new();
        for g in ["floor", "walls", "front"] {
            let gi = room.node(g).expect("group");
            for (i, n) in room.nodes.iter().enumerate() {
                if !room.is_below(i, gi) {
                    continue;
                }
                let t = room.world(i);
                for p in &n.primitives {
                    for k in p.indices.chunks(3) {
                        shell.push(
                            [0, 1, 2].map(|j| {
                                t.transform_point3(Vec3::from(p.positions[k[j] as usize]))
                            }),
                        );
                    }
                }
            }
        }
        let aspect = 16.0 / 9.0;
        for (yaw, pitch, dist) in [
            (180.0f32, 0.18, 1.9),
            (180.0, 0.18, MAX_DIST),
            (150.0, 0.5, MAX_DIST),
            (210.0, -0.1, 2.5),
            (180.0, 1.2, MAX_DIST),
        ] {
            w.cam = CameraMachine::new(View::Stand, w.pose(&world.layout));
            w.orbit.yaw = yaw.to_radians();
            w.orbit.pitch = pitch;
            w.orbit.dist = dist;
            let p = w.pose(&world.layout);
            let inv = p.view_proj(aspect).inverse();
            for py in 0..36 {
                for px in 0..64 {
                    let n = bevy::math::Vec2::new(
                        (px as f32 + 0.5) / 64.0 * 2.0 - 1.0,
                        1.0 - (py as f32 + 0.5) / 36.0 * 2.0,
                    );
                    let far = inv.project_point3(n.extend(0.5));
                    let d = (far - p.eye).normalize();
                    let hit = shell
                        .iter()
                        .filter_map(|t| ocw_assets::mesh::ray_triangle(p.eye, d, t))
                        .fold(f32::INFINITY, f32::min);
                    assert!(
                        hit < 40.0,
                        "yaw {yaw}° pitch {pitch} dist {dist}: pixel ({px}, {py}) sees the clear colour"
                    );
                }
            }
        }
    }

    /// 4P W-P2 / W-P7, the line of sight: for every camera view –
    /// *Overview*, *Wall* of each hook, *Stand* every 15° of yaw and 10° of
    /// pitch at three distances, *Part* for every hotspot, *Bench*,
    /// *Mirror*, *Dress* both ways with the face and the body regions'
    /// close-ups, *Try on* – the lines from the eye to the stand bike's box
    /// corners, every part hotspot, every body hotspot and the rider's head
    /// pass no decoration item of a fully decorated room (worlds, medals,
    /// trophies, 15 photos, 8 jerseys).
    #[test]
    fn no_decoration_stands_in_any_line_of_sight() {
        use crate::workshop::camera::{CameraMachine, MAX_DIST, MAX_PITCH, MIN_DIST, MIN_PITCH};
        use ocw_assets::workshop::decor::{
            self, DecorInput, Earned, JerseyLook, WallPhoto, WorldRidden,
        };
        let world = World::new();
        let mut w = world.open();
        let input = DecorInput {
            seed: decor::seed_of("Ada Rider"),
            rider: "Ada Rider".into(),
            earned: Earned {
                worlds: ["Tenerife", "Black Forest", "Andorra", "Liechtenstein"]
                    .iter()
                    .map(|p| WorldRidden {
                        id: p.to_lowercase(),
                        place: (*p).into(),
                        year: 2026,
                        km: 500.0,
                    })
                    .collect(),
                every_world: true,
                total_km: 12_000.0,
                total_climb_m: 60_000.0,
                ..Earned::default()
            },
            photos: (0..15)
                .map(|k| WallPhoto {
                    id: format!("p{k}"),
                    caption: "Teide, 2026-11-18".into(),
                    taken_unix: k,
                })
                .collect(),
            jerseys: vec![
                JerseyLook {
                    body: 0xC0392B,
                    trim: 0xFFFFFF,
                    second: 0xC0392B,
                };
                8
            ],
            ..DecorInput::default()
        };
        let plan = decor::decor_plan(&world.layout, &input);
        assert!(plan.items.len() > 40);
        let boxes = world.boxes(&w);
        let mut targets: Vec<Vec3> = boxes[w.stand].to_vec();
        targets.extend(world.anchors.iter().map(|(_, a)| *a));
        targets.extend(world.layout.rider_hotspots(w.rider_scale));
        let mut views = vec![View::Overview, View::Bench, View::Mirror, View::TryOn];
        views.extend((0..world.layout.hooks.len()).map(View::Wall));
        views.extend(world.anchors.iter().map(|(_, a)| View::Part(*a)));
        for front in [false, true] {
            views.push(View::Dress {
                front,
                face: true,
                part: None,
            });
            views.push(View::Dress {
                front,
                face: false,
                part: None,
            });
            for i in 0..4 {
                views.push(View::Dress {
                    front,
                    face: false,
                    part: Some(i),
                });
            }
        }
        let mut eyes: Vec<(String, Vec3)> = Vec::new();
        for v in views {
            w.cam = CameraMachine::new(v, w.pose(&world.layout));
            eyes.push((format!("{v:?}"), w.pose(&world.layout).eye));
        }
        let mut pitch = MIN_PITCH;
        while pitch <= MAX_PITCH + 1e-4 {
            for k in 0..24 {
                for dist in [MIN_DIST, 1.9, MAX_DIST] {
                    w.cam = CameraMachine::new(View::Stand, w.pose(&world.layout));
                    w.orbit.yaw = k as f32 * std::f32::consts::PI / 12.0;
                    w.orbit.pitch = pitch;
                    w.orbit.dist = dist;
                    eyes.push((
                        format!("Stand {k} {pitch:.2} {dist}"),
                        w.pose(&world.layout).eye,
                    ));
                }
            }
            pitch += 10f32.to_radians();
        }
        for (name, eye) in &eyes {
            for t in &targets {
                for it in &plan.items {
                    assert!(
                        !it.hits_segment(*eye, *t),
                        "{name}: {:?} at {} between the eye {eye} and {t}",
                        it.kind,
                        it.centre
                    );
                }
            }
        }
    }

    /// 4P W-P5, the photo wall (Q39: automatic, no pinning): `workshop
    /// photos` (and a tap on the wall) flies there, the arrows move the
    /// focus from photo to photo, Enter / A or a tap shows one large, ← →
    /// step through them large, Back returns to the wall, Back again to the
    /// room.
    #[test]
    fn the_photo_wall_by_keys_and_taps() {
        let world = World::new();
        let mut w = world.open();
        world.settle(&mut w);
        let (c, _) = ocw_assets::workshop::decor::photo_wall_area(&world.layout);
        w.photos = (0..3)
            .map(|k| c + Vec3::new(-1.0 + k as f32, 0.0, -0.02))
            .collect();
        world.step(&mut w, &[Act::PhotoWall]);
        world.settle(&mut w);
        assert_eq!(w.view(), View::PhotoWall);
        let p = w.pose(&world.layout);
        assert!(p.eye.z < p.target.z, "facing the front wall");
        // The photos on the window, inside it.
        let pts = world.with_ctx(&w, |w, ctx| w.photo_points(ctx));
        assert!(pts.iter().all(|p| p.is_some()));
        // The first photo is at an end of the row: one way or the other.
        let sel = w.photo_sel;
        world.step(&mut w, &[Act::Left]);
        if w.photo_sel == sel {
            world.step(&mut w, &[Act::Right]);
        }
        assert_ne!(w.photo_sel, sel, "the focus moved");
        world.step(&mut w, &[Act::Confirm]);
        world.settle(&mut w);
        assert!(matches!(w.view(), View::Photo(_)));
        let first = w.photo_sel;
        world.step(&mut w, &[Act::Right]);
        assert_eq!(w.photo_sel, (first + 1) % 3, "the next one large");
        world.step(&mut w, &[Act::Back]);
        world.settle(&mut w);
        assert_eq!(w.view(), View::PhotoWall);
        // A tap on a photo shows it large.
        let at = pts[2].unwrap();
        world.step(&mut w, &[Act::Activate(at)]);
        world.settle(&mut w);
        assert_eq!(w.view(), View::Photo(w.photos[2]));
        world.step(&mut w, &[Act::Back]);
        world.settle(&mut w);
        world.step(&mut w, &[Act::Back]);
        world.settle(&mut w);
        assert_eq!(w.view(), View::Overview);
        // Every view keeps the eye inside: the wall and a photo large.
        let (lo, hi) = world.layout.camera_box();
        for v in [View::PhotoWall, View::Photo(w.photos[0])] {
            w.cam = crate::workshop::camera::CameraMachine::new(v, w.pose(&world.layout));
            let e = w.pose(&world.layout).eye;
            assert!(
                e.cmpge(lo - 1e-3).all() && e.cmple(hi + 1e-3).all(),
                "{v:?} {e}"
            );
        }
    }

    /// The fly-in from the roller-shutter door: 1.2 s from high at the
    /// front wall, inside the room (4P W-P1), any input ends it at once.
    #[test]
    fn the_fly_in_plays_and_any_input_skips_it() {
        let world = World::new();
        let mut w = world.open();
        let goal = w.pose(&world.layout);
        w.fly_in(&world.layout);
        let start = w.pose(&world.layout);
        let (lo, hi) = world.layout.camera_box();
        assert!(
            start.eye.z > ocw_assets::workshop::FRONT_Z - 0.5
                && start.eye.cmpge(lo).all()
                && start.eye.cmple(hi).all(),
            "at the door, inside: {}",
            start.eye
        );
        let mut frames = 0;
        while w.cam.moving() {
            world.step(&mut w, &[]);
            frames += 1;
            assert!(frames < 100);
        }
        assert!((70..=74).contains(&frames), "1.2 s: {frames}");
        assert!(w.pose(&world.layout).eye.distance(goal.eye) < 1e-3);
        // Skipped by a key.
        let mut w = world.open();
        w.fly_in(&world.layout);
        world.step(&mut w, &[]);
        world.step(&mut w, &[Act::Right]);
        assert!(!w.cam.moving(), "any input ends it");
        assert!(w.pose(&world.layout).eye.distance(goal.eye) < 1e-3);
    }

    /// `?open=mirror` in the browser: the fly-in, the mirror and the
    /// dressing room by script, a picker opened and closed – the camera
    /// comes to rest every time (the body markers need it at rest).
    #[test]
    fn the_dressing_room_comes_to_rest_after_the_fly_in() {
        let world = World::new();
        let mut w = world.open();
        w.page_back = true;
        w.fly_in(&world.layout);
        world.step(&mut w, &[]);
        world.step(&mut w, &[Act::Station(4), Act::Confirm]);
        world.settle(&mut w);
        assert!(matches!(w.view(), View::Dress { .. }), "{:?}", w.view());
        assert!(!w.cam.moving(), "at rest in the dressing room");
        assert!(w.dress.set(None, MirrorSlot::Kit(Slot::Shorts)));
        world.step(&mut w, &[Act::Confirm]);
        world.settle(&mut w);
        assert!(!w.cam.moving(), "at rest at the legs");
        world.step(&mut w, &[Act::Back]);
        world.settle(&mut w);
        assert!(w.picker.is_none());
        assert!(!w.cam.moving(), "at rest again: {:?}", w.view());
    }

    /// Selected, the camera flies to the item (the user, 2026-12-01:
    /// "and when selected, have the camera fly there"): a part marker to
    /// the part's close-up, a body marker to its region's close-up – the
    /// item beside the picker (left third; upright above the panel).
    #[test]
    fn a_selected_marker_flies_the_camera_to_its_item() {
        let world = World::new();
        let mut w = world.open();
        world.step(&mut w, &[Act::Confirm]);
        world.settle(&mut w);
        let (pts, _) = world.ctx_points(&w);
        world.step(&mut w, &[Act::Activate(pts[3].unwrap())]);
        world.settle(&mut w);
        assert!(w.picker.is_some());
        let anchor = world.anchors[3].1;
        let n = w.pose(&world.layout).project(16.0 / 9.0, anchor).unwrap();
        assert!(
            (n.x + 0.35).abs() < 0.08 && n.y.abs() < 0.1,
            "left third: {n}"
        );
        // Upright: above the panel.
        w.aspect = 390.0 / 844.0;
        let n = w
            .pose(&world.layout)
            .project(390.0 / 844.0, anchor)
            .unwrap();
        assert!(
            n.x.abs() < 0.08 && (n.y - 0.48).abs() < 0.08,
            "upper quarter: {n}"
        );
        w.aspect = 16.0 / 9.0;
        world.step(&mut w, &[Act::Back]);
        world.settle(&mut w);
        assert_eq!(w.view(), View::Stand, "Back flies back");
        // The dressing room: the legs' marker → the legs framed, the shorts.
        world.step(&mut w, &[Act::Station(4)]);
        world.settle(&mut w);
        world.step(&mut w, &[Act::Confirm]);
        world.settle(&mut w);
        let whole = w.pose(&world.layout);
        let legs = Region::ALL.iter().position(|r| *r == Region::Legs).unwrap();
        let p = world.with_ctx(&w, |w, ctx| w.rider_points(ctx)[legs].unwrap());
        world.step(&mut w, &[Act::Activate(p)]);
        world.settle(&mut w);
        assert!(
            matches!(w.view(), View::Dress { part: Some(i), .. } if i == legs),
            "{:?}",
            w.view()
        );
        let close = w.pose(&world.layout);
        let spot = world.spots[legs];
        assert!(
            close.eye.distance(spot) < whole.eye.distance(spot) - 0.3,
            "closer"
        );
        let n = close.project(16.0 / 9.0, spot).unwrap();
        assert!((n.x + 0.35).abs() < 0.1, "beside the picker: {n}");
        world.step(&mut w, &[Act::Back]);
        world.settle(&mut w);
        assert!(matches!(
            w.view(),
            View::Dress {
                part: None,
                face: false,
                ..
            }
        ));
    }

    #[test]
    fn stand_hotspots_by_direction_slot_keys_and_pointer() {
        let world = World::new();
        let mut w = world.open();
        world.step(&mut w, &[Act::Confirm]);
        world.settle(&mut w);
        assert_eq!(w.view(), View::Stand);
        let n = world.anchors.len();
        // LB / RB step through the slot list, wrapping.
        world.step(&mut w, &[Act::SlotPrev]);
        assert_eq!(w.hotspot, n - 1);
        world.step(&mut w, &[Act::SlotNext, Act::SlotNext]);
        assert_eq!(w.hotspot, 1);
        // Directions move in screen space: to the nearest one that way.
        let (pts, _) = world.ctx_points(&w);
        let from = w.hotspot;
        world.step(&mut w, &[Act::Left]);
        let to = w.hotspot;
        assert_ne!(to, from);
        assert!(pts[to].unwrap().x < pts[from].unwrap().x);
        // Mouse hover focuses, a click opens the picker on that slot.
        let (pts, _) = world.ctx_points(&w);
        let target = (from + 3) % n;
        world.step(
            &mut w,
            &[Act::Point(pts[target].unwrap() + Vec2::new(5.0, 0.0))],
        );
        assert_eq!(w.hotspot, target);
        world.step(&mut w, &[Act::Activate(pts[target].unwrap())]);
        let p = w.picker.as_ref().expect("picker open");
        assert_eq!(p.slot, world.anchors[target].0);
        assert!(matches!(w.view(), View::Part(_)));
        // Back closes the picker: the stand view again.
        world.step(&mut w, &[Act::Back]);
        assert!(w.picker.is_none());
        assert_eq!(w.view(), View::Stand);
        // Orbit and zoom only move the camera.
        let before = w.orbit;
        world.step(
            &mut w,
            &[Act::Orbit(Vec2::new(0.2, 0.1), 0.0), Act::Zoom(1.0)],
        );
        assert!(w.orbit.yaw > before.yaw && w.orbit.dist < before.dist);
        world.step(&mut w, &[Act::ResetView]);
        assert_eq!(w.orbit, Orbit::default());
    }

    #[test]
    fn a_click_on_a_wall_bike_flies_there_then_swaps_and_on_the_stand_bike_opens_the_stand() {
        let world = World::new();
        let mut w = world.open();
        world.settle(&mut w);
        let (_, rects) = world.ctx_points(&w);
        let r = rects[3].expect("bike 3 in view");
        let centre = (r.0 + r.1) / 2.0;
        world.step(&mut w, &[Act::Point(centre)]);
        assert_eq!(w.focus, 3, "hover focuses");
        // A click flies to it on the wall (the user, 2026-12-01); a
        // click on it there swaps it onto the stand.
        world.step(&mut w, &[Act::Activate(centre)]);
        assert_eq!(w.view(), View::Wall(3));
        world.settle(&mut w);
        let (_, rects) = world.ctx_points(&w);
        let r = rects[3].expect("in front");
        world.step(&mut w, &[Act::Activate((r.0 + r.1) / 2.0)]);
        assert_eq!(w.swap.map(|s| s.to), Some(3));
        world.settle(&mut w);
        let (_, rects) = world.ctx_points(&w);
        let r = rects[3].unwrap();
        world.step(&mut w, &[Act::Activate((r.0 + r.1) / 2.0)]);
        assert_eq!(w.view(), View::Stand);
    }

    /// The bench (spec 4D): Confirm there opens the catalogue; its pages
    /// open with Confirm and close with Back; a frameset's dialog buys it
    /// as a new bike, which hangs on a new hook where the "+" was.
    #[test]
    fn the_bench_catalogue_buys_a_bike_onto_a_new_hook() {
        let mut world = World::new();
        world.wallet.grant("Ann", 5_000);
        let mut w = world.open();
        world.step(&mut w, &[Act::Station(3)]);
        assert_eq!(w.view(), View::Bench);
        world.step(&mut w, &[Act::Confirm]);
        let p = w.picker.as_ref().expect("the catalogue");
        assert_eq!(p.bench, Some(BenchPage::Top));
        assert!(p.rows.len() <= 6);
        // Road bikes: the framesets page.
        world.step(&mut w, &[Act::Confirm]);
        let p = w.picker.as_ref().unwrap();
        assert_eq!(p.bench, Some(BenchPage::Type(ocw_core::BikeType::Road)));
        let carbon = p
            .rows
            .iter()
            .position(|r| r.part.as_deref() == Some("frame.road.upper"))
            .unwrap();
        world.step(&mut w, &[Act::Row(carbon), Act::Confirm]);
        let d = w
            .picker
            .as_ref()
            .unwrap()
            .dialog
            .clone()
            .expect("buy dialog");
        assert_eq!(d.buttons[d.focus].label, "Cancel");
        let out = world.step(&mut w, &[Act::Up, Act::Confirm]);
        assert_eq!(out, vec![Out::Line("bikes.buy frame.road.upper".into())]);
        // The app runs the line: the garage has the bike, the wall a hook.
        world
            .wallet
            .buy_bike(
                ocw_assets::shipped::catalogue(),
                "Ann",
                "frame.road.upper",
                &[],
            )
            .unwrap();
        world.step(&mut w, &[]);
        assert_eq!(w.bikes.len(), 8);
        assert_eq!(w.bikes[7], "road-2");
        assert_eq!(w.stand, 0, "the stand keeps its bike");
        assert!(w.caption.as_deref().unwrap().contains("new hook"));
        // Back: the top page (on the Road row), Back: closed, at the bench.
        world.step(&mut w, &[Act::Back]);
        let p = w.picker.as_ref().unwrap();
        assert_eq!((p.bench, p.focus), (Some(BenchPage::Top), 0));
        world.step(&mut w, &[Act::Back]);
        assert!(w.picker.is_none());
        assert_eq!(w.view(), View::Bench);
        // The "+" hook opens the same catalogue, the camera on the hook.
        world.step(&mut w, &[Act::Catalogue { plus: true }]);
        assert_eq!(w.view(), View::Wall(8));
        assert_eq!(w.picker.as_ref().unwrap().bench, Some(BenchPage::Top));
        // Selling it from the bench's last page frees the hook.
        let sell = w.picker.as_ref().unwrap().rows.len() - 1;
        world.step(&mut w, &[Act::RowClick(sell)]);
        let p = w.picker.as_ref().unwrap();
        assert_eq!(p.bench, Some(BenchPage::Sell));
        assert_eq!(p.rows[0].kind, Kind::SellBike("road-2".into()));
        world.step(&mut w, &[Act::Confirm, Act::Up]);
        let out = world.step(&mut w, &[Act::Confirm]);
        assert_eq!(out, vec![Out::Line("bikes.sell road-2".into())]);
        world.wallet.sell_bike("Ann", "road-2").unwrap();
        world.step(&mut w, &[]);
        assert_eq!(w.bikes.len(), 7);
    }

    /// Opens the mirror's picker of kit `slot`.
    fn open_kit(world: &World, w: &mut Workshop, slot: Slot) {
        world.step(w, &[Act::Station(4), Act::Confirm]);
        world.settle(w);
        assert!(w.dress.set(None, MirrorSlot::Kit(slot)));
        world.step(w, &[Act::Confirm]);
    }

    /// The kit's colours (spec §14 Phase 4, 4N Q30 (a)): the shorts,
    /// socks, shoes and gloves are picked from item tiles with a row of
    /// colour swatches above them – ↑ from the first tile row to the
    /// swatches, ← / → along them (a draft shown live on the rider),
    /// Confirm applies it as a `kit.design` line, ↓ back to the same
    /// tile; the pointer's hover selects a swatch, a click applies it; the
    /// item tiles still preview and buy; Back restores the saved look.
    #[test]
    fn kit_pickers_are_tiles_with_a_swatch_row() {
        use super::super::designer::Field;
        use ocw_core::bike::PALETTE;
        for (slot, field) in [
            (Slot::Shorts, Field::Shorts),
            (Slot::Socks, Field::Socks),
            (Slot::Shoes, Field::Shoes),
            (Slot::Gloves, Field::Gloves),
        ] {
            let world = World::new();
            let mut w = world.open();
            open_kit(&world, &mut w, slot);
            let p = w.picker.as_ref().expect("kit picker");
            assert!(
                p.tiles() && p.of_the_rider() && !p.is_designer(),
                "{slot:?}"
            );
            let s = p.swatches.as_ref().expect("a swatch row");
            assert_eq!(s.field, field);
            assert_eq!(s.colours.len(), PALETTE.len() + 1, "standard + palette");
            assert_eq!(s.focus.swatch, 0, "the standard colour selected");
            assert!(!p.on_swatches(), "the focus starts on the worn item");
            assert!(
                p.rows.iter().all(|r| r.part.is_some()),
                "{slot:?}: only items among the tiles"
            );
        }
        // Each tile's picture frames the item: the shorts' legs, the
        // socks' and shoes' feet, the gloves' hands.
        use ocw_render::thumbs::RiderShot;
        for (slot, shot) in [
            (Slot::Shorts, RiderShot::Legs),
            (Slot::Socks, RiderShot::Feet),
            (Slot::Shoes, RiderShot::Feet),
            (Slot::Gloves, RiderShot::Hands),
        ] {
            assert_eq!(MirrorSlot::Kit(slot).shot(), shot, "{slot:?}");
        }
        let world = World::new();
        let mut w = world.open();
        open_kit(&world, &mut w, Slot::Gloves);
        let gloves = |w: &Workshop| w.design_preview().unwrap().design.gloves;
        let focus = |w: &Workshop| w.picker.as_ref().unwrap().focus;
        // → on the tiles moves over the items, the colour stays.
        world.step(&mut w, &[Act::Right]);
        assert_eq!(focus(&w), 1);
        assert_eq!(gloves(&w), None);
        let worn = world.with_ctx(&w, |w, ctx| w.rider_look(ctx).1);
        let item = w.picker.as_ref().unwrap().rows[1].part.clone().unwrap();
        let model = &ocw_assets::shipped::catalogue().get(&item).unwrap().model;
        assert!(
            worn.contains(model),
            "the focused item on the rider: {worn:?}"
        );
        // ↑ to the swatches, → twice: the second palette colour, live.
        world.step(&mut w, &[Act::Up]);
        assert!(w.picker.as_ref().unwrap().on_swatches());
        world.step(&mut w, &[Act::Right, Act::Right]);
        assert_eq!(gloves(&w), Some(PALETTE[1]));
        world.step(&mut w, &[Act::Left]);
        assert_eq!(gloves(&w), Some(PALETTE[0]));
        // ↓ back to the same item tile: the colour was only a preview, the
        // saved one (the standard) is back (spec 4R).
        world.step(&mut w, &[Act::Down]);
        let p = w.picker.as_ref().unwrap();
        assert!(!p.on_swatches());
        assert_eq!(p.focus, 1);
        assert_eq!(gloves(&w), None);
        // Confirm on the swatch row applies the colour.
        world.step(&mut w, &[Act::Up, Act::Right, Act::Right]);
        let out = world.step(&mut w, &[Act::Confirm]);
        let [Out::Line(l)] = out.as_slice() else {
            panic!("{out:?}")
        };
        assert!(
            l.starts_with("kit.design ") && l.contains(&format!("--gloves {}", PALETTE[1])),
            "{l}"
        );
        // The view: the selected swatch outlined, the row focused, named.
        let v =
            super::super::swatch_row_view(w.picker.as_ref().unwrap().swatches.as_ref().unwrap());
        assert_eq!((v.selected, v.focused), (2, true));
        assert_eq!(v.colours.len(), 13);
        assert_eq!(v.colours[2], PALETTE[1]);
        assert_eq!(v.colours[0], Field::Gloves.standard_colour());
        assert_eq!(v.standard, Some(0), "the standard swatch marked");
        assert_eq!(v.label, format!("Colour of the gloves: {}", PALETTE[1]));
        // The pointer: hovering a swatch selects it, a click applies it.
        world.step(&mut w, &[Act::Swatch(5)]);
        assert_eq!(gloves(&w), Some(PALETTE[4]));
        let out = world.step(&mut w, &[Act::SwatchClick(7)]);
        let [Out::Line(l)] = out.as_slice() else {
            panic!("{out:?}")
        };
        assert!(l.contains(&format!("--gloves {}", PALETTE[6])), "{l}");
        // Hovering an item tile moves the focus there; a click on a shop
        // tile opens its buy dialog as before.
        let shop = w
            .picker
            .as_ref()
            .unwrap()
            .rows
            .iter()
            .position(|r| r.kind == Kind::Shop)
            .expect("gloves in the shop");
        world.step(&mut w, &[Act::Row(shop)]);
        let p = w.picker.as_ref().unwrap();
        assert!(!p.on_swatches());
        assert_eq!(p.focus, shop);
        world.step(&mut w, &[Act::RowClick(shop)]);
        assert!(w.picker.as_ref().unwrap().dialog.is_some());
        world.step(&mut w, &[Act::Back]);
        assert!(w.picker.as_ref().unwrap().dialog.is_none());
        // Back restores the saved look (no draft).
        world.step(&mut w, &[Act::Back]);
        assert!(w.picker.is_none());
        assert!(w.design_preview().is_none());
        // The helmet and the jersey have their colour rows too since the
        // dressing room (4C, v7.96): the shell's and the jersey's colour.
        let helmet = Picker::kit(Slot::Helmet, Vec::new(), ocw_core::RiderLook::default());
        assert_eq!(
            helmet.swatches.as_ref().map(|s| s.field),
            Some(crate::workshop::designer::Field::Helmet)
        );
        assert!(helmet.tiles());
        let jersey = Picker::kit(Slot::Jersey, Vec::new(), ocw_core::RiderLook::default());
        assert_eq!(
            jersey.swatches.as_ref().map(|s| s.field),
            Some(crate::workshop::designer::Field::First)
        );
        let helmet = picker::kit_rows(
            ocw_assets::shipped::catalogue(),
            world.wallet.get("Ann").unwrap(),
            Slot::Helmet,
        );
        assert!(helmet.iter().all(|r| !matches!(r.kind, Kind::Design(_))));
    }

    /// A colour already chosen is the selected swatch when the picker
    /// opens (4N Q30 (a)).
    #[test]
    fn the_swatch_row_selects_the_worn_colour() {
        use super::super::designer::Field;
        let mut look = ocw_core::RiderLook::default();
        look.design.socks = Some(ocw_core::bike::PALETTE[3]);
        let p = Picker::kit(Slot::Socks, Vec::new(), look);
        let s = p.swatches.as_ref().unwrap();
        assert_eq!(s.focus.swatch, 4);
        assert_eq!(s.selected(), Some(ocw_core::bike::PALETTE[3]));
        assert_eq!(s.field, Field::Socks);
        assert_eq!(s.name(0), "standard (white)");
    }

    #[test]
    fn picker_preview_buy_and_dialog_flow() {
        let mut world = World::new();
        let mut w = world.open();
        world.step(&mut w, &[Act::Confirm]);
        world.settle(&mut w);
        let tyres = world
            .anchors
            .iter()
            .position(|(s, _)| *s == Slot::Tyres)
            .unwrap();
        w.hotspot = tyres;
        world.step(&mut w, &[Act::Confirm]);
        let base_look = {
            let boxes = world.boxes(&w);
            let ctx = Ctx {
                cat: ocw_assets::shipped::catalogue(),
                garage: world.wallet.get("Ann").unwrap(),
                balance: 500,
                waiting: false,
                layout: &world.layout,
                size: Vec2::new(1920.0, 1080.0),
                anchors: &world.anchors,
                boxes: &boxes,
                character: ocw_core::Character::default(),
                look: ocw_core::RiderLook::default(),
                rider_spots: &world.spots,
            };
            w.stand_look(&ctx)
        };
        // Down: the first shop row, previewed on the bike.
        world.step(&mut w, &[Act::Down]);
        let p = w.picker.as_ref().unwrap();
        let part = p.preview().unwrap().to_string();
        let boxes = world.boxes(&w);
        let ctx = Ctx {
            cat: ocw_assets::shipped::catalogue(),
            garage: world.wallet.get("Ann").unwrap(),
            balance: 500,
            waiting: false,
            layout: &world.layout,
            size: Vec2::new(1920.0, 1080.0),
            anchors: &world.anchors,
            boxes: &boxes,
            character: ocw_core::Character::default(),
            look: ocw_core::RiderLook::default(),
            rider_spots: &world.spots,
        };
        let model = ocw_assets::shipped::catalogue()
            .get(&part)
            .unwrap()
            .model
            .clone();
        let (models, _) = w.stand_look(&ctx);
        assert!(
            models.contains(&model) && !base_look.0.contains(&model),
            "live preview"
        );
        // Confirm: the buy dialog with Cancel focused; Confirm on Cancel
        // does nothing; Up + Confirm buys.
        world.step(&mut w, &[Act::Confirm]);
        let d = w.picker.as_ref().unwrap().dialog.clone().expect("dialog");
        assert_eq!(d.buttons[d.focus].label, "Cancel");
        assert!(world.step(&mut w, &[Act::Confirm]).is_empty());
        assert!(w.picker.as_ref().unwrap().dialog.is_none());
        world.step(&mut w, &[Act::Action]);
        let out = world.step(&mut w, &[Act::Up, Act::Confirm]);
        assert_eq!(
            out,
            vec![Out::Line(format!("workshop.buy {part} --bike road"))]
        );
        world
            .wallet
            .buy(ocw_assets::shipped::catalogue(), "Ann", "road", &part)
            .unwrap();
        world.step(&mut w, &[]);
        assert!(w.changed);
        // Compare: pin, move, unpin.
        world.step(&mut w, &[Act::Compare, Act::Down]);
        assert!(w.picker.as_ref().unwrap().pinned.is_some());
        world.step(&mut w, &[Act::Compare]);
        assert!(w.picker.as_ref().unwrap().pinned.is_none());
        // LB / RB in the picker: the next slot's picker.
        world.step(&mut w, &[Act::SlotNext]);
        assert_eq!(w.picker.as_ref().unwrap().slot, world.anchors[tyres + 1].0);
        // Back twice: picker closed, overview; leaving applies.
        world.step(&mut w, &[Act::Back, Act::Back]);
        assert_eq!(w.view(), View::Overview);
        assert_eq!(
            world.step(&mut w, &[Act::Back]),
            vec![Out::Leave {
                apply: true,
                then: None
            }]
        );
    }

    /// The models and paint on the stand bike (with the live preview).
    fn stand_models(world: &World, w: &Workshop) -> (Vec<String>, Option<Rgb>) {
        let boxes = world.boxes(w);
        let ctx = Ctx {
            cat: ocw_assets::shipped::catalogue(),
            garage: world.wallet.get("Ann").unwrap(),
            balance: world.wallet.balance("Ann"),
            waiting: false,
            layout: &world.layout,
            size: Vec2::new(1920.0, 1080.0),
            anchors: &world.anchors,
            boxes: &boxes,
            character: ocw_core::Character::default(),
            look: ocw_core::RiderLook::default(),
            rider_spots: &world.spots,
        };
        w.stand_look(&ctx)
    }

    /// Opens the stand bike's picker of `slot`.
    fn open_slot(world: &World, w: &mut Workshop, slot: Slot) {
        world.step(w, &[Act::Confirm]);
        world.settle(w);
        w.hotspot = world.anchors.iter().position(|(s, _)| *s == slot).unwrap();
        world.step(w, &[Act::Confirm]);
    }

    /// The bike stand's tiles (spec 4B *Tiles*): the part pickers and the
    /// paint are tile grids, the kit, the bench and the character lists;
    /// the focus moves over the grid with the arrows (keyboard and the
    /// gamepad's pad / stick give the same actions), the mouse's hover and
    /// a click or tap; the stand bike shows the focused tile at once, a
    /// confirm (or click / tap) applies through the dialog, Cancel keeps
    /// the picker, Back restores the fitted part.
    #[test]
    fn tiles_move_preview_apply_and_cancel_with_every_input() {
        let world = World::new();
        let mut w = world.open();
        open_slot(&world, &mut w, Slot::Wheels);
        let p = w.picker.as_ref().unwrap();
        assert!(p.tiles());
        // Equipped base wheels, then four road wheelsets in the shop.
        assert_eq!(p.rows.len(), 5, "{:?}", p.rows);
        let fitted = stand_models(&world, &w);
        let model_of = |w: &Workshop| {
            let id = w.picker.as_ref().unwrap().preview().unwrap().to_string();
            ocw_assets::shipped::catalogue()
                .get(&id)
                .unwrap()
                .model
                .clone()
        };
        // Keyboard / gamepad: → one tile, ↓ one row (3 columns), ← back,
        // ↑ at the top stays.
        world.step(&mut w, &[Act::Right]);
        assert_eq!(w.picker.as_ref().unwrap().focus, 1);
        assert!(
            stand_models(&world, &w).0.contains(&model_of(&w)),
            "preview"
        );
        world.step(&mut w, &[Act::Down]);
        assert_eq!(w.picker.as_ref().unwrap().focus, 4);
        world.step(&mut w, &[Act::Down]);
        assert_eq!(w.picker.as_ref().unwrap().focus, 4, "the last row holds");
        world.step(&mut w, &[Act::Left]);
        assert_eq!(w.picker.as_ref().unwrap().focus, 3);
        world.step(&mut w, &[Act::Up]);
        assert_eq!(w.picker.as_ref().unwrap().focus, 0);
        world.step(&mut w, &[Act::Up]);
        assert_eq!(w.picker.as_ref().unwrap().focus, 0);
        assert_eq!(stand_models(&world, &w), fitted, "the base tile");
        // Mouse hover: focus and preview at once.
        world.step(&mut w, &[Act::Row(2)]);
        assert_eq!(w.picker.as_ref().unwrap().focus, 2);
        let previewed = model_of(&w);
        assert!(stand_models(&world, &w).0.contains(&previewed));
        // A click / tap on a tile: focused and the dialog (apply); Cancel
        // keeps the picker and the preview.
        world.step(&mut w, &[Act::RowClick(1)]);
        let p = w.picker.as_ref().unwrap();
        assert_eq!(p.focus, 1);
        let d = p.dialog.clone().expect("the buy dialog");
        assert_eq!(d.buttons[d.focus].label, "Cancel");
        world.step(&mut w, &[Act::Confirm]);
        assert!(w.picker.as_ref().unwrap().dialog.is_none());
        assert!(stand_models(&world, &w).0.contains(&model_of(&w)));
        // Confirm on the focused tile, then the buy button: applied.
        let part = w.picker.as_ref().unwrap().preview().unwrap().to_string();
        world.step(&mut w, &[Act::Confirm]);
        let out = world.step(&mut w, &[Act::Up, Act::Confirm]);
        assert_eq!(
            out,
            vec![Out::Line(format!("workshop.buy {part} --bike road"))]
        );
        // Back: the fitted part again (nothing was bought in this test).
        world.step(&mut w, &[Act::Right, Act::Back]);
        assert!(w.picker.is_none());
        assert_eq!(stand_models(&world, &w), fitted, "cancel restores");
    }

    /// The paint is tiles too, previewed on the frame; the bench and the
    /// jersey designer stay lists; the mirror's kit and character pickers
    /// are tiles of the rider (spec §14 Phase 4, 4N).
    #[test]
    fn paint_tiles_preview_the_colour() {
        let world = World::new();
        let mut w = world.open();
        open_slot(&world, &mut w, Slot::Paint);
        let p = w.picker.as_ref().unwrap();
        assert!(p.tiles());
        let before = stand_models(&world, &w).1;
        world.step(&mut w, &[Act::Right]);
        let after = stand_models(&world, &w).1;
        assert_ne!(before, after);
        assert_eq!(
            Some(after),
            w.picker.as_ref().unwrap().preview_paint(),
            "the focused colour on the frame"
        );
        world.step(&mut w, &[Act::Back]);
        assert_eq!(stand_models(&world, &w).1, before);
        let kit = Picker::kit(Slot::Helmet, Vec::new(), ocw_core::RiderLook::default());
        assert!(kit.tiles() && kit.of_the_rider());
        let mut catalogue = Picker::new(Slot::Frame, Vec::new());
        catalogue.bench = Some(bench::BenchPage::Top);
        assert!(!catalogue.tiles());
        let body = Picker::character(picker::CharSlot::Body, &ocw_core::RiderLook::default());
        assert!(body.tiles() && body.of_the_rider());
        let designer = Picker::designer(
            super::super::designer::DesignPage::Jersey,
            ocw_core::RiderLook::default(),
        );
        assert!(!designer.tiles());
    }

    /// The mirror's pickers as tiles (spec §14 Phase 4, 4N), with every
    /// input: the arrows (keyboard and pad: three columns) move the focus
    /// over the hair styles and the rider shows the focused one at once;
    /// the pointer's hover focuses and previews; Confirm and a click keep
    /// a choice (one `character` line each); Back restores the saved look.
    /// Each tile's look is the rider's with that row (the picture's key).
    #[test]
    fn the_mirror_picker_is_tiles_with_every_input() {
        let world = World::new();
        let mut w = world.open();
        world.step(&mut w, &[Act::Station(4)]);
        world.step(&mut w, &[Act::Confirm]);
        world.settle(&mut w);
        assert!(w.dress.set(None, MirrorSlot::Char(picker::CharSlot::Hair)));
        world.step(&mut w, &[Act::Confirm]);
        let ctx_char = ocw_core::Character::default();
        let shown = |w: &Workshop| world.with_ctx(w, |w, ctx| w.rider_look(ctx).0.hair);
        let p = w.picker.as_ref().unwrap();
        assert!(p.tiles() && p.of_the_rider());
        assert_eq!(p.rows.len(), ocw_core::character::HAIR_STYLES.len());
        assert_eq!(p.focus, ctx_char.hair as usize, "the current style");
        // Each tile's own look: that row's style.
        for (i, r) in p.rows.iter().enumerate() {
            let c = world.with_ctx(&w, |w, ctx| w.rider_look_with(ctx, Some(r)).0);
            assert_eq!(c.hair as usize, i);
        }
        // Keyboard / pad arrows on the grid.
        world.step(&mut w, &[Act::Right]);
        assert_eq!(w.picker.as_ref().unwrap().focus, 1);
        assert_eq!(shown(&w), 1, "previewed at once");
        world.step(&mut w, &[Act::Down]);
        assert_eq!(
            w.picker.as_ref().unwrap().focus,
            1 + ocw_client::part_tiles::COLUMNS
        );
        world.step(&mut w, &[Act::Left, Act::Up]);
        assert_eq!(w.picker.as_ref().unwrap().focus, 0);
        // Hover: focus and preview.
        world.step(&mut w, &[Act::Row(9)]);
        assert_eq!(shown(&w), 9);
        // Confirm keeps it.
        let out = world.step(&mut w, &[Act::Confirm]);
        assert_eq!(out.len(), 1);
        assert!(
            matches!(&out[0], Out::Line(l) if l.starts_with("character --hair")),
            "{out:?}"
        );
        // A click on a tile keeps that one.
        let out = world.step(&mut w, &[Act::RowClick(5)]);
        assert_eq!(w.picker.as_ref().unwrap().focus, 5);
        assert!(
            matches!(&out[0], Out::Line(l) if l.starts_with("character --hair")),
            "{out:?}"
        );
        // Back: the picker closes, the saved look shows again.
        world.step(&mut w, &[Act::Right, Act::Back]);
        assert!(w.picker.is_none());
        assert_eq!(shown(&w), ctx_char.hair, "Back restores");
        // The helmets' picker is tiles too: each row its helmet on the rider.
        assert!(w.dress.set(None, MirrorSlot::Kit(Slot::Helmet)));
        world.step(&mut w, &[Act::Confirm]);
        let p = w.picker.as_ref().unwrap();
        assert!(p.tiles());
        let kits: Vec<Vec<String>> = p
            .rows
            .iter()
            .filter(|r| r.part.is_some())
            .map(|r| world.with_ctx(&w, |w, ctx| w.rider_look_with(ctx, Some(r)).1))
            .collect();
        assert!(kits.len() > 1);
        assert!(kits.windows(2).any(|k| k[0] != k[1]), "{kits:?}");
    }

    /// Spec 4R, P1: a focus, a hover or ← / → only previews; a press
    /// chooses; leaving the item (the pointer away, the focus on) and Back
    /// bring the saved choice back. The hair tiles stand for every free
    /// character choice (body shapes, beards, skin …).
    #[test]
    fn a_tile_is_only_previewed_until_it_is_pressed() {
        let world = World::new();
        let mut w = world.open();
        world.step(&mut w, &[Act::Station(4)]);
        world.step(&mut w, &[Act::Confirm]);
        world.settle(&mut w);
        assert!(w.dress.set(None, MirrorSlot::Char(picker::CharSlot::Hair)));
        world.step(&mut w, &[Act::Confirm]);
        let look = ocw_core::RiderLook::default();
        let saved = ocw_core::Character::default().hair as usize;
        let shown = |w: &Workshop| world.with_ctx(w, |w, ctx| w.rider_look(ctx).0.hair);
        let p = w.picker.as_ref().unwrap();
        assert_eq!(
            p.chosen_row(&look),
            Some(saved),
            "the saved style is chosen"
        );
        assert!(!p.previewing(&look), "nothing previewed on opening");
        // ← / → and the hover move the focus: no line, a preview.
        let mut lines = Vec::new();
        for a in [Act::Right, Act::Right, Act::Row(9), Act::Left, Act::Down] {
            lines.extend(world.step(&mut w, &[a]));
        }
        assert!(lines.is_empty(), "no press, no change: {lines:?}");
        let p = w.picker.as_ref().unwrap();
        assert_ne!(p.focus, saved);
        assert!(p.is_previewed(p.focus, &look) && p.previewing(&look));
        assert!(p.is_chosen(saved, &look) && !p.is_chosen(p.focus, &look));
        assert_eq!(shown(&w) as usize, p.focus, "the rider shows the preview");
        // The pointer leaves: the saved choice is shown again.
        let out = world.step(&mut w, &[Act::Row(9), Act::RowLeave]);
        assert!(out.is_empty());
        let p = w.picker.as_ref().unwrap();
        assert_eq!(p.focus, saved);
        assert!(!p.previewing(&look));
        assert_eq!(shown(&w) as usize, saved);
        // A press chooses: one `character` line, nothing before it.
        let out = world.step(&mut w, &[Act::Row(5), Act::Confirm]);
        assert!(
            matches!(&out[..], [Out::Line(l)] if l.starts_with("character --hair")),
            "{out:?}"
        );
        // Back: the preview of another tile is gone with the picker.
        world.step(&mut w, &[Act::Right, Act::Back]);
        assert!(w.picker.is_none());
        assert_eq!(shown(&w) as usize, saved, "Back restores");
    }

    /// Spec 4R, P1: the jersey designer's ← / → preview a field; a click
    /// selects a row and no longer steps its value; the focus moving on
    /// puts the field back; a press applies the whole design line.
    #[test]
    fn the_designer_previews_with_the_arrows_and_a_click_only_selects() {
        use super::super::designer::{DesignPage, Field};
        let world = World::new();
        let mut w = world.open();
        world.step(&mut w, &[Act::Station(4)]);
        world.step(&mut w, &[Act::Confirm]);
        world.settle(&mut w);
        assert!(w.dress.set(None, MirrorSlot::Design(DesignPage::Kit)));
        world.step(&mut w, &[Act::Confirm]);
        let p = w.picker.as_ref().unwrap();
        assert!(p.is_designer());
        let saved = ocw_core::RiderLook::default();
        let socks = p
            .rows
            .iter()
            .position(|r| r.kind == Kind::Design(Field::Socks))
            .unwrap();
        // A click selects the row; its value stays.
        let out = world.step(&mut w, &[Act::RowClick(socks)]);
        let p = w.picker.as_ref().unwrap();
        assert!(out.is_empty());
        assert_eq!(p.focus, socks);
        assert_eq!(p.design.unwrap().1, saved, "a click does not step");
        assert!(!p.field_previewed());
        // → previews the next colour: the draft, no line.
        let out = world.step(&mut w, &[Act::Right]);
        let p = w.picker.as_ref().unwrap();
        assert!(out.is_empty());
        assert_ne!(p.design.unwrap().1.design.socks, saved.design.socks);
        assert!(p.field_previewed() && p.previewing(&saved));
        // A hover over another row, the pointer leaving: the preview stays
        // (it was stepped on purpose; the way to √ crosses other rows).
        let before = p.design.unwrap().1;
        world.step(&mut w, &[Act::Row(socks + 1), Act::RowLeave]);
        let p = w.picker.as_ref().unwrap();
        assert_eq!((p.focus, p.design.unwrap().1), (socks, before));
        // The focus moves on: the field is back to the saved one.
        world.step(&mut w, &[Act::Down]);
        let p = w.picker.as_ref().unwrap();
        assert_eq!(p.design.unwrap().1, saved);
        assert!(!p.previewing(&saved));
        // Preview again, a click on another row: restored too.
        world.step(&mut w, &[Act::Up, Act::Right]);
        assert!(w.picker.as_ref().unwrap().field_previewed());
        world.step(&mut w, &[Act::RowClick(socks + 1), Act::RowClick(socks)]);
        assert_eq!(w.picker.as_ref().unwrap().design.unwrap().1, saved);
        // A press applies the design with the previewed socks.
        let out = world.step(&mut w, &[Act::Right, Act::Confirm]);
        assert!(
            matches!(&out[..], [Out::Line(l)] if l.starts_with("kit.design ") && l.contains("--socks #")),
            "{out:?}"
        );
        assert!(
            !w.picker.as_ref().unwrap().field_previewed(),
            "now the saved one"
        );
        // Back with a new preview: nothing is applied, the picker is gone.
        let out = world.step(&mut w, &[Act::Right, Act::Back]);
        assert!(out.iter().all(|o| !matches!(o, Out::Line(_))), "{out:?}");
        assert!(w.picker.is_none());
    }

    /// Spec 4R, P1: the swatch row of a kit picker (socks): ← / → and the
    /// hover preview a colour, leaving the row puts the saved colour back,
    /// only a press (Confirm, a click) chooses it.
    #[test]
    fn a_colour_swatch_is_only_previewed_until_it_is_pressed() {
        let world = World::new();
        let mut w = world.open();
        world.step(&mut w, &[Act::Station(4)]);
        world.step(&mut w, &[Act::Confirm]);
        world.settle(&mut w);
        assert!(w.dress.set(None, MirrorSlot::Kit(Slot::Socks)));
        world.step(&mut w, &[Act::Confirm]);
        let saved = ocw_core::RiderLook::default();
        let p = w.picker.as_ref().unwrap();
        let s = p.swatches.as_ref().expect("the socks' colour row");
        assert_eq!(s.saved, s.focus.swatch);
        let home = s.saved;
        // The hover previews, no line.
        let out = world.step(&mut w, &[Act::Swatch(4)]);
        assert!(out.is_empty());
        let p = w.picker.as_ref().unwrap();
        assert!(p.swatch_previewed() && p.previewing(&saved));
        assert_eq!(
            p.design.unwrap().1.design.socks,
            Some(ocw_core::bike::PALETTE[3])
        );
        // Hovering a tile (leaving the row) puts the colour back.
        world.step(&mut w, &[Act::Row(0)]);
        let p = w.picker.as_ref().unwrap();
        assert_eq!(p.swatches.as_ref().unwrap().focus.swatch, home);
        assert_eq!(p.design.unwrap().1, saved);
        // A press on a swatch chooses it: the line, and it is the saved one.
        let out = world.step(&mut w, &[Act::SwatchClick(4)]);
        assert!(
            matches!(&out[..], [Out::Line(l)] if l.contains("--socks")),
            "{out:?}"
        );
        let p = w.picker.as_ref().unwrap();
        assert_eq!(p.swatches.as_ref().unwrap().saved, 4);
        assert!(!p.swatch_previewed());
    }

    /// "Dressing room ›" at the right edge of the stand and the room (the
    /// user's iPhone, 2026-12-02: "similar to the workshop switch arrow,
    /// make one for the dressing room to go there from the bike stand"):
    /// shown at the stand and in the room, not during the fly-in, not over
    /// a picker, not in the dressing room; the rightmost item of the
    /// arrows' ring at the stand and in the room; Enter on it, or its tap
    /// (`Act::ToDressing`), flies into the dressing room.
    #[test]
    fn the_dressing_room_arrow_at_the_stand_and_in_the_room() {
        let world = World::new();
        let mut w = world.open();
        w.fly_in(&world.layout);
        assert!(!w.shows_to_dressing(), "not during the fly-in");
        world.settle(&mut w);
        assert_eq!(w.view(), View::Overview);
        assert!(w.shows_to_dressing(), "in the room's overview");
        // The stand: shown; the arrows reach it as the rightmost item.
        world.step(&mut w, &[Act::Station(2)]);
        world.settle(&mut w);
        assert_eq!(w.view(), View::Stand);
        assert!(w.shows_to_dressing(), "at the stand");
        let reach = |w: &mut Workshop| {
            for _ in 0..(Slot::ALL.len() + 2) {
                if w.to_dressing_focus {
                    break;
                }
                world.step(w, &[Act::Right]);
            }
        };
        reach(&mut w);
        assert!(w.to_dressing_focus, "the arrows reach Dressing room ›");
        world.step(&mut w, &[Act::Right]);
        assert!(
            w.to_dressing_focus,
            "nothing further right: it keeps the focus"
        );
        world.step(&mut w, &[Act::Left]);
        assert!(!w.to_dressing_focus, "Left: back onto a part's marker");
        reach(&mut w);
        // Enter flies into the dressing room.
        world.step(&mut w, &[Act::Confirm]);
        assert!(w.dressing(), "Enter on it: the dressing room");
        assert!(w.cam.moving(), "a flight, as to a station");
        assert!(!w.shows_to_dressing(), "not in the dressing room");
        world.settle(&mut w);
        assert!(matches!(w.view(), View::Dress { .. }));
        // Back to the stand: a part's picker hides it; its tap (the
        // pointer event) from the stand flies there.
        world.step(&mut w, &[Act::Station(2)]);
        world.settle(&mut w);
        world.step(&mut w, &[Act::Confirm]);
        if w.picker.is_some() {
            assert!(!w.shows_to_dressing(), "not over the stand's picker");
            world.step(&mut w, &[Act::Back]);
            world.settle(&mut w);
        }
        assert!(w.shows_to_dressing());
        world.step(&mut w, &[Act::ToDressing]);
        world.settle(&mut w);
        assert!(
            matches!(w.view(), View::Dress { .. }),
            "the tap: the dressing room"
        );
        // From the bench too.
        world.step(&mut w, &[Act::Station(3)]);
        world.settle(&mut w);
        assert!(w.shows_to_dressing(), "at the bench");
        world.step(&mut w, &[Act::ToDressing]);
        world.settle(&mut w);
        assert!(w.dressing());
        // In the room the arrows reach it too (the rightmost item).
        world.step(&mut w, &[Act::Station(0)]);
        world.settle(&mut w);
        for _ in 0..12 {
            if w.to_dressing_focus {
                break;
            }
            world.step(&mut w, &[Act::Right]);
        }
        assert!(w.to_dressing_focus, "the room's arrows reach it");
        world.step(&mut w, &[Act::Confirm]);
        world.settle(&mut w);
        assert!(w.dressing(), "Enter in the room: the dressing room");
        // The scene's own tap on it (a phone's touch: the button's click
        // may not come) flies there too; a tap beside it does not.
        world.step(&mut w, &[Act::Station(2)]);
        world.settle(&mut w);
        world.step(&mut w, &[Act::Activate(Vec2::new(1700.0, 700.0))]);
        assert!(!w.dressing(), "below the button: not it");
        world.settle(&mut w);
        if w.picker.is_some() {
            world.step(&mut w, &[Act::Back]);
            world.settle(&mut w);
        }
        world.step(&mut w, &[Act::Station(2)]);
        world.settle(&mut w);
        world.step(&mut w, &[Act::Activate(Vec2::new(1880.0, 545.0))]);
        assert!(w.dressing(), "a tap on Dressing room ›: the dressing room");
        assert!(to_dressing_hit(
            Vec2::new(390.0, 844.0),
            Vec2::new(313.0, 422.0)
        ));
        assert!(!to_dressing_hit(
            Vec2::new(390.0, 844.0),
            Vec2::new(200.0, 422.0)
        ));
    }

    /// The garage door's "Go Ride! 🚴🏻" (the user, 2026-12-05: 'Add a new
    /// button on the garage door "Go Ride! 🚴🏻"'; spec 4C *Go Ride*):
    /// shown where "Dressing room ›" shows, not from the account page; the
    /// topmost item of the arrows' ring; Enter on it, its click and a tap
    /// on it leave the workshop into the ride (the menu closed).
    #[test]
    fn go_ride_at_the_garage_door() {
        let ride = vec![Out::Leave {
            apply: false,
            then: Some(GO_RIDE_THEN.into()),
        }];
        let world = World::new();
        let mut w = world.open();
        w.fly_in(&world.layout);
        assert!(!w.shows_go_ride(), "not during the fly-in");
        world.settle(&mut w);
        assert!(w.shows_go_ride(), "in the room's overview");
        // Looking at the door, the sign is on it.
        {
            let size = Vec2::new(1920.0, 1080.0);
            let door = ocw_render::workshop::go_ride_sign(&world.layout);
            let look = camera::Pose::new(Vec3::new(door.x, 1.6, 1.5), door);
            let at = go_ride_point(&look, &world.layout, size);
            assert!(
                (at - size / 2.0).length() < 200.0,
                "on the door, near the middle: {at:?}"
            );
            assert_eq!(Some(at), door_point(&look, &world.layout, size));
        }
        // On the door (the user, 2026-12-07), not in the top left corner
        // where the account page's "back" button is.
        {
            let size = Vec2::new(1920.0, 1080.0);
            let pose = w.pose(&world.layout);
            let at = go_ride_point(&pose, &world.layout, size);
            assert!(
                at.x > 300.0 || at.y > 200.0,
                "not in the top left corner: {at:?}"
            );
            let door = ocw_render::workshop::go_ride_sign(&world.layout);
            let (c, d) = world.layout.shutter;
            assert!(
                (door.x - c.x).abs() < d.x * 0.5
                    && door.y > c.y - d.y * 0.5
                    && door.y < c.y + d.y * 0.5
                    && (door.z - c.z).abs() < 0.01,
                "the sign hangs on the shutter door"
            );
        }
        // The room: Up reaches it as the topmost item, Enter rides.
        for _ in 0..12 {
            if w.go_ride_focus {
                break;
            }
            world.step(&mut w, &[Act::Up]);
        }
        assert!(w.go_ride_focus, "the room's arrows reach Go Ride");
        assert!(!w.to_dressing_focus);
        world.step(&mut w, &[Act::Up]);
        assert!(w.go_ride_focus, "nothing further up: it keeps the focus");
        assert_eq!(world.step(&mut w, &[Act::Confirm]), ride, "Enter rides");
        // Its click (the pointer event).
        let mut w = world.open();
        world.settle(&mut w);
        assert_eq!(world.step(&mut w, &[Act::GoRide]), ride, "its click rides");
        // A tap on it (the scene's own tap).
        let mut w = world.open();
        world.settle(&mut w);
        let size = Vec2::new(1920.0, 1080.0);
        let pose = w.pose(&world.layout);
        let at = go_ride_point(&pose, &world.layout, size);
        assert!(go_ride_hit(&pose, &world.layout, size, at));
        assert!(!go_ride_hit(&pose, &world.layout, size, size / 2.0));
        assert_eq!(
            world.step(&mut w, &[Act::Activate(at)]),
            ride,
            "a tap on it rides"
        );
        // Not in the dressing room, not over a picker, not from the
        // account page.
        let mut w = world.open();
        world.settle(&mut w);
        world.step(&mut w, &[Act::ToDressing]);
        world.settle(&mut w);
        assert!(
            w.dressing() && !w.shows_go_ride(),
            "not in the dressing room"
        );
        world.step(&mut w, &[Act::Station(2)]);
        world.settle(&mut w);
        world.step(&mut w, &[Act::Confirm]);
        if w.picker.is_some() {
            assert!(!w.shows_go_ride(), "not over the stand's picker");
        }
        let mut w = world.open();
        world.settle(&mut w);
        w.page_back = true;
        assert!(!w.shows_go_ride(), "not from the account page");
        assert!(world.step(&mut w, &[Act::GoRide]).is_empty());
        assert_eq!(GO_RIDE, "Go Ride! 🚴🏻");
    }

    /// The window sizes of the placement checks: a desktop window, the
    /// default 1280 x 720 and an upright phone.
    const SIZES: [Vec2; 3] = [
        Vec2::new(1920.0, 1080.0),
        Vec2::new(1280.0, 720.0),
        Vec2::new(390.0, 844.0),
    ];

    /// A frame's context with the stand bike's real anchors.
    fn real_ctx<'a>(
        world: &'a World,
        boxes: &'a [[Vec3; 8]],
        anchors: &'a [(Slot, Vec3)],
        size: Vec2,
    ) -> Ctx<'a> {
        Ctx {
            cat: ocw_assets::shipped::catalogue(),
            garage: world.wallet.get("Ann").unwrap(),
            balance: world.wallet.balance("Ann"),
            waiting: false,
            layout: &world.layout,
            size,
            anchors,
            boxes,
            character: ocw_core::Character::default(),
            look: ocw_core::RiderLook::default(),
            rider_spots: &world.spots,
        }
    }

    /// The stand bike's anchors of profile `p` (world), as the app puts
    /// them (`super::super::geometry`).
    fn stand_anchors(world: &World, p: ProfileId) -> Vec<(Slot, Vec3)> {
        let models = ocw_render::workshop::BikeModels::default();
        let built = models.get(p, &[]);
        let pose = ocw_render::workshop::bike_pose(&world.layout, 0, 0, None, &built);
        built
            .anchors
            .iter()
            .filter_map(|(s, a)| Some((Slot::parse(s)?, pose.0 + pose.1 * *a)))
            .collect()
    }

    /// The markers as drawn: no two closer than the spacing (they do not
    /// overlap), each within the set distance of its part's point.
    fn assert_apart(drawn: &[Option<Vec2>], parts: &[Option<Vec2>], size: Vec2, what: &str) {
        use ocw_render::workshop::{MARKER_MAX_OFFSET, MARKER_SPACING};
        let on = |p: &Option<Vec2>| {
            p.filter(|a| a.x >= 0.0 && a.y >= 0.0 && a.x <= size.x && a.y <= size.y)
        };
        for (i, (d, a)) in drawn.iter().zip(parts).enumerate() {
            let (Some(d), Some(a)) = (on(d), on(a)) else {
                continue;
            };
            assert!(
                d.distance(a) <= MARKER_MAX_OFFSET + 1e-3,
                "{what}: marker {i} {} px from its part",
                d.distance(a)
            );
            for (j, e) in drawn.iter().enumerate().skip(i + 1) {
                if on(&parts[j]).is_none() {
                    continue;
                }
                if let Some(e) = on(e) {
                    assert!(
                        d.distance(e) >= MARKER_SPACING - 0.5,
                        "{what}: markers {i} and {j} overlap ({} px)",
                        d.distance(e)
                    );
                }
            }
        }
    }

    /// Every point reached from `from` by the directions (keys, D-pad).
    fn reached_by_directions(points: &[Option<Vec2>], from: usize) -> Vec<usize> {
        let mut seen = vec![from];
        let mut k = 0;
        while k < seen.len() {
            for d in [Dir::Left, Dir::Right, Dir::Up, Dir::Down] {
                if let Some(n) = nav::next_in_direction(points, seen[k], d)
                    && !seen.contains(&n)
                {
                    seen.push(n);
                }
            }
            k += 1;
        }
        seen
    }

    /// The user (2026-12-17): "make sure that every category where the
    /// parts go (on the bike/torso) has a blue selectable button. when the
    /// buttons are overlaying each other, move them a little further
    /// apart, still so that they are marking what they change." At the
    /// stand, every bike's slot with options has its marker on the window,
    /// a click on each opens that slot, the directions and LB / RB reach
    /// every one, and in the standard views (the orbit's start, turned
    /// both ways, from behind) no two overlap and each stays near its
    /// part.
    #[test]
    fn every_bike_slot_has_its_button_apart_from_the_others() {
        let world = World::new();
        let cat = ocw_assets::shipped::catalogue();
        for p in ProfileId::ALL {
            let anchors = stand_anchors(&world, p);
            let slots: Vec<Slot> = anchors.iter().map(|(s, _)| *s).collect();
            for s in ocw_assets::coverage::bike_categories(cat, p.bike()) {
                assert!(slots.contains(&s), "{p:?}: no button for {s:?}");
            }
            for size in SIZES {
                let mut w = world.open();
                let boxes = world.boxes(&w);
                let ctx = real_ctx(&world, &boxes, &anchors, size);
                w.update(&[Act::Confirm], &ctx);
                for _ in 0..120 {
                    w.update(&[], &ctx);
                    w.tick(1.0 / 60.0);
                }
                assert_eq!(w.view(), View::Stand);
                let start = w.orbit.yaw;
                for (k, yaw) in [0.0, 0.8, -0.8, std::f32::consts::PI]
                    .into_iter()
                    .enumerate()
                {
                    w.orbit.yaw = start + yaw;
                    let drawn = w.hotspot_points(&ctx);
                    let parts = w.hotspot_anchor_points(&ctx);
                    assert_apart(&drawn, &parts, size, &format!("{p:?} {size} yaw {yaw}"));
                    if k > 0 {
                        continue;
                    }
                    // From the front: every marker on the window, each
                    // hit where it is drawn, every one reached.
                    for (i, d) in drawn.iter().enumerate() {
                        let d = d.unwrap_or_else(|| panic!("{p:?} {size}: {:?} hidden", slots[i]));
                        // (An upright phone sees the bike wider than the
                        // window: there the markers off it are not drawn.)
                        let inside = d.x >= 0.0 && d.y >= 0.0 && d.x <= size.x && d.y <= size.y;
                        if size.x < size.y {
                            if !inside {
                                continue;
                            }
                        } else {
                            assert!(inside, "{p:?} {size}: {:?} at {d} off the window", slots[i]);
                        }
                        assert_eq!(
                            nav::hit(&drawn, d, 0.0),
                            Some(i),
                            "{p:?} {size}: {:?}",
                            slots[i]
                        );
                    }
                    let reached = reached_by_directions(&drawn, 0);
                    assert_eq!(
                        reached.len(),
                        drawn.len(),
                        "{p:?} {size}: the directions reach {reached:?}"
                    );
                }
                w.orbit.yaw = start;
                // A click on each marker opens its slot's picker.
                for (i, anchor) in anchors.iter().enumerate() {
                    let at = w.hotspot_points(&ctx)[i].unwrap();
                    if at.x < 0.0 || at.y < 0.0 || at.x > size.x || at.y > size.y {
                        continue;
                    }
                    w.update(&[Act::Activate(at)], &ctx);
                    assert_eq!(
                        w.picker.as_ref().map(|x| x.slot),
                        Some(anchor.0),
                        "{p:?} {size}: the click at {at} (dressing room button there: {}, Go Ride: {}, view {:?}, hit {:?})",
                        to_dressing_hit(size, at),
                        go_ride_hit(&w.pose(&world.layout), &world.layout, size, at),
                        w.view(),
                        nav::hit(&w.hotspot_points(&ctx), at, 0.0)
                    );
                    w.update(&[Act::Back], &ctx);
                    for _ in 0..90 {
                        w.update(&[], &ctx);
                        w.tick(1.0 / 60.0);
                    }
                    assert_eq!(w.view(), View::Stand);
                }
            }
        }
    }

    /// The rider's side of the same rule: a button for every category
    /// (`Region`), each on the window in the whole-rider view, a click on
    /// each opens its category, the directions reach every one; in the
    /// whole view and in every close-up the buttons do not overlap and
    /// stay near their parts.
    #[test]
    fn every_rider_category_has_its_button_apart_from_the_others() {
        let world = World::new();
        for size in SIZES {
            let mut w = world.open();
            let boxes = world.boxes(&w);
            let ctx = real_ctx(&world, &boxes, &world.anchors, size);
            let settle = |w: &mut Workshop| {
                for _ in 0..120 {
                    w.update(&[], &ctx);
                    w.tick(1.0 / 60.0);
                }
            };
            w.update(&[Act::Station(4)], &ctx);
            settle(&mut w);
            w.update(&[Act::Confirm], &ctx);
            settle(&mut w);
            assert!(matches!(w.view(), View::Dress { .. }), "{size}");
            // Close the first picker: the whole rider.
            if w.picker.is_some() {
                w.update(&[Act::Back], &ctx);
                settle(&mut w);
            }
            let whole = w.view();
            let drawn = w.rider_points(&ctx);
            let parts = w.rider_anchor_points(&ctx);
            assert_eq!(drawn.len(), Region::ALL.len());
            assert_apart(&drawn, &parts, size, &format!("whole rider {size}"));
            for (i, d) in drawn.iter().enumerate() {
                let d = d.unwrap_or_else(|| panic!("{size}: {:?} hidden", Region::ALL[i]));
                assert!(d.x >= 0.0 && d.y >= 0.0 && d.x <= size.x && d.y <= size.y);
            }
            let reached = reached_by_directions(&drawn, w.dress.hotspot);
            assert_eq!(
                reached.len(),
                drawn.len(),
                "{size}: the directions reach {reached:?}"
            );
            // Each button opens its category; its close-up keeps the
            // buttons apart too.
            for (i, r) in Region::ALL.into_iter().enumerate() {
                let at = w.rider_points(&ctx)[i].unwrap();
                w.update(&[Act::Activate(at)], &ctx);
                assert_eq!(w.dress.slot(), r.slot(), "{size}: {r:?}");
                assert_eq!(Region::ALL[w.dress.hotspot], r);
                let p = w.picker.as_ref().expect("its picker");
                match r.slot() {
                    MirrorSlot::Kit(s) => assert_eq!(p.slot, s, "{r:?}"),
                    MirrorSlot::Char(c) => assert_eq!(p.character, Some(c), "{r:?}"),
                    s => panic!("{s:?}"),
                }
                settle(&mut w);
                let drawn = w.rider_points(&ctx);
                let parts = w.rider_anchor_points(&ctx);
                assert_apart(&drawn, &parts, size, &format!("{r:?} close-up {size}"));
                w.update(&[Act::Back], &ctx);
                settle(&mut w);
                assert_eq!(w.view(), whole, "{size}: back to the whole rider");
            }
        }
    }
}
