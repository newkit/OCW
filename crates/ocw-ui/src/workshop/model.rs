//! The workshop scene as a Bevy-free model (spec 14 Phase 4, 4A, 4T): the
//! bike on the stand and the ones on the wall, the camera's view, the swap
//! and the open panel. Input arrives as abstract [`Act`]s; what the app has
//! to do comes back as [`Out`]: console command lines (the menu's rule,
//! 3.2.1: menu, console and scripts share one code path) and leaving.
//!
//! The workshop is its panel ([`super::pages`]): the tabs *Bike*, *Clothes*
//! and *Rider*, each a list whose rows open pages; the camera shows beside
//! it what they are about. A press on a part of the bike or the rider opens
//! its row. Back goes one level up and leaves from the list; leaving applies
//! the changes ([`Out::Leave`]), never before (4L Q1).
//!
//! *Room* shows the whole room without the panel: a press on a bike of the
//! wall puts it on the stand ([`SWAP_S`]), the bench and the "+" hook open
//! *My bikes*, the mirror the clothes, the photo wall its photos, the door
//! rides. Back leads to the panel again.

use bevy::math::{Vec2, Vec3};
use ocw_assets::parts::{Catalogue, Slot};
use ocw_assets::workshop::Layout;
use ocw_core::{ProfileId, Rgb};

use super::camera::{self, CameraMachine, Orbit, Pose, Poses, Shot, View};
use super::input::Act;
use super::nav::{self, Dir, Rect};
use super::order::{Access, GroupId, RowId, Tab, What};
use super::pages::Open;
use super::wallet::{Bike, Garage};
use ocw_render::workshop_page::Target;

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

/// What the model needs to know about the world this frame.
pub struct Ctx<'a> {
    pub cat: &'a Catalogue,
    pub garage: &'a Garage,
    pub balance: i64,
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
    pub weight_kg: f64,
    /// The standing rider's hotspots (world; [`Region::ALL`] order).
    pub rider_spots: &'a [Vec3],
    /// Whether the rider may change things here (4T).
    pub access: Access,
    /// A purchase can be taken back.
    pub undo: bool,
    /// What the last purchase did, and whether it can still be taken back.
    pub offer: Option<(&'a str, bool)>,
    /// Why the last change did not happen (the account refused it).
    pub refused: Option<&'a str>,
    /// The account has not answered the last purchase, sale or repair yet.
    pub waiting: bool,
    /// Whose hearts these are, where that has to be said (*My bikes*).
    pub wallet: Option<&'a str>,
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
    pub swap: Option<Swap>,
    /// The open panel (4T).
    pub page: Option<Open>,
    /// The tab open last: *Room*'s way back.
    pub tab: Tab,
    /// Lines and steps of this frame, in their order.
    pub(super) later: Vec<Out>,
    /// What just happened, in the room ("Not bought").
    pub caption: Option<String>,
    /// The account has not answered the last purchase, sale or repair.
    pub(super) waiting: bool,
    pub cam: CameraMachine,
    pub orbit: Orbit,
    /// Something changed that leaving applies.
    pub changed: bool,
    /// The rider turned about the vertical by a drag (rad).
    pub yaw: f32,
    /// *Go Ride!* pressed while a bike was on its way to the stand: once it
    /// is there.
    ride_after_swap: bool,
    /// How the rider stands for what the camera shows ([`Shot::yaw`]), on
    /// the way there (rad).
    facing: f32,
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
    /// The zoom of the room and beside the panel: what is looked at from
    /// × this as far ([`ROOM_ZOOM`]; a pinch, the wheel, + / −; back to 1
    /// with another view or Reset).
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
    /// The window's shape (width / height; the close-ups frame for it).
    pub aspect: f32,
    /// A phone on its side: the panel's share of its width.
    side: Option<f32>,
    /// The menu's page about the rider is open beside them (on an upright
    /// phone: below).
    pub menu_below: bool,
    /// The room's item with the focus (the arrows, the left stick and the
    /// D-pad move it to the nearest item that way, hover takes it, Enter /
    /// A selects it; the user, 2026-12-01: "allow selecting items
    /// (mouseclick, selecting the focused items by navigating with cursor
    /// keys or left gamepad stick)"). `None`: the one nearest the middle
    /// once the camera stops.
    pub room_sel: Option<RoomItem>,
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
/// wall, behind most of the room's views. When it cannot be seen, or in a
/// portrait window, the sign hangs over the free floor at the bottom
/// ([`ocw_render::workshop::go_ride_place`]).
pub fn go_ride_point(pose: &camera::Pose, layout: &Layout, size: Vec2) -> Vec2 {
    ocw_render::workshop::go_ride_place(size, door_point(pose, layout, size))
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

/// The room views' pitch range when turned (rad).
pub const ROOM_PITCH: (f32, f32) = (-0.45, 0.6);
/// The eye keeps this far inside the room's walls, floor and ceiling (m;
/// 4P W-P1: 0.3 m for every view, the orbit included).
pub const ROOM_MARGIN: f32 = ocw_assets::workshop::CAMERA_MARGIN;

/// How fast the rider turns round (rad/s).
pub const TURN_RAD_S: f32 = 7.0;
/// The room views' zoom range ([`Workshop::room_zoom`]: < 1 closer).
pub const ROOM_ZOOM: (f32, f32) = (0.55, 1.3);

impl Workshop {
    /// The room with the garage's bikes, the active one on the stand; the
    /// workshop opens at its panel ([`Self::at_panel`]).
    pub fn open(garage: &Garage, layout: &Layout) -> Self {
        let bikes: Vec<String> = garage.bikes.iter().map(|b| b.id.clone()).collect();
        let stand = bikes.iter().position(|b| *b == garage.active).unwrap_or(0);
        let orbit = Orbit::default();
        let at = Poses {
            layout,
            scale: 1.0,
            aspect: 16.0 / 9.0,
            side: None,
            menu_below: false,
            zoom: 1.0,
        }
        .pose(View::Overview, &orbit);
        Self {
            bikes,
            stand,
            focus: stand,
            plus: false,
            swap: None,
            page: None,
            tab: Tab::Bike,
            later: Vec::new(),
            caption: None,
            waiting: false,
            cam: CameraMachine::new(View::Overview, at),
            orbit,
            changed: false,
            yaw: 0.0,
            ride_after_swap: false,
            facing: 0.0,
            rider_scale: 1.0,
            page_back: false,
            room: false,
            room_zoom: 1.0,
            room_turn: Vec2::ZERO,
            photos: Vec::new(),
            photo_sel: 0,
            aspect: 16.0 / 9.0,
            side: None,
            menu_below: false,
            room_sel: None,
            go_ride_focus: false,
        }
    }

    /// Opens at `tab`'s list, the camera where it shows it.
    pub fn at_panel(&mut self, tab: Tab, layout: &Layout) {
        self.open_tab(tab);
        let view = View::List(match tab {
            Tab::Bike => Shot::Bike,
            _ => Shot::Body,
        });
        self.go(view, layout);
        self.cam.finish();
    }

    /// The rider is on the stand bike (*On the bike*).
    pub fn trying_on(&self) -> bool {
        self.view() == View::TryOn
    }

    /// The rider shows: a list or a page of theirs, or on the bike.
    pub fn dressing(&self) -> bool {
        self.trying_on() || self.view().shot().is_some_and(Shot::of_the_rider)
    }

    /// How the standing rider is turned (rad about the vertical): to the
    /// camera, or their back to it.
    pub fn rider_yaw(&self) -> f32 {
        self.yaw + if self.trying_on() { 0.0 } else { self.facing }
    }

    /// The helmet hangs on its hook (spec 14 Phase 4, 4N Q28): on the pages
    /// of the head, but the helmet's own.
    pub fn helmet_off(&self) -> bool {
        self.dressing() && self.panel_shows() && self.bare_head().0
    }

    /// Where the rider's parts are on the window
    /// ([`super::picker::Region::ALL`]).
    pub fn rider_points(&self, ctx: &Ctx) -> Vec<Option<Vec2>> {
        let pose = self.pose(ctx.layout);
        ctx.rider_spots
            .iter()
            .map(|p| pose.to_screen(ctx.size, *p))
            .collect()
    }

    /// The part of the rider under `at` (4C *Dressing room*, v7.96: a
    /// click anywhere on the torso, the legs … – the nearest one's middle within
    /// a seventh of the rider's height on the screen; not under the panel).
    pub fn rider_hit(&self, ctx: &Ctx, at: Vec2) -> Option<usize> {
        if self.on_panel(ctx, at) {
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

    /// The part of the stand's bike under `at`: the nearest one's middle
    /// within a quarter of the bike's width.
    pub fn bike_hit(&self, ctx: &Ctx, at: Vec2) -> Option<usize> {
        if self.on_panel(ctx, at) {
            return None;
        }
        let rect = self.bike_rects(ctx).get(self.stand).copied().flatten();
        let wide = rect.map_or(0.0, |(a, b)| b.x - a.x);
        let most = (ctx.size.y / 6.0).max(48.0);
        nav::hit(&self.part_points(ctx), at, (wide / 4.0).clamp(48.0, most))
    }

    /// Whether `at` is on the open panel: left of its edge, or on an
    /// upright phone below it.
    pub fn on_panel(&self, ctx: &Ctx, at: Vec2) -> bool {
        let page = self.page.as_ref().is_some_and(|o| o.row.is_some());
        self.panel_shows() && ocw_render::workshop_page::on_panel(ctx.size, at, page)
    }

    /// The look the rider shows now (spec 4C, 4T): the rider's, with what is
    /// tried on, and the worn kit's models.
    pub fn rider_look(&self, ctx: &Ctx) -> (ocw_core::RiderLook, Vec<String>) {
        self.dressed(ctx, self.page.as_ref().and_then(Open::shown))
    }

    pub fn view(&self) -> View {
        self.cam.view
    }

    /// The camera pose shown now.
    pub fn pose(&self, layout: &Layout) -> Pose {
        let poses = Poses {
            layout,
            scale: self.rider_scale,
            aspect: self.aspect,
            side: self.side,
            menu_below: self.menu_below,
            zoom: self.room_zoom,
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
        if self.room_zoom != 1.0 && self.cam.view.shot().is_none() {
            p.eye = p.target + (p.eye - p.target) * self.room_zoom;
        }
        // Every view, the orbit and the moves between them keep the eye
        // inside the room (4P W-P1: the room is closed; shortened along
        // the line of sight, never a jump).
        p.eye = inside_room(p.eye, p.target, layout);
        p
    }

    pub(super) fn go(&mut self, view: View, layout: &Layout) {
        self.go_for(view, layout, camera::MOVE_S);
    }

    /// Flies to `view` in `dur` seconds from where the camera is now; the
    /// new view starts unturned and unzoomed.
    pub(super) fn go_for(&mut self, view: View, layout: &Layout, dur: f32) {
        let now = self.pose(layout);
        self.go_ride_focus = false;
        self.room_zoom = 1.0;
        self.room_turn = Vec2::ZERO;
        self.room_sel = None;
        if let Some(shot) = view.shot().filter(|s| s.of_the_rider()) {
            if self.dressing() {
                self.unturn();
            } else {
                self.yaw = 0.0;
                self.facing = shot.yaw();
            }
        } else if view == View::TryOn {
            self.yaw = 0.0;
        }
        self.cam.go_for(view, now, dur);
    }

    /// What a drag turned the rider by belongs to what was open then: they
    /// turn back (the short way) to how the next one shows them.
    pub(super) fn unturn(&mut self) {
        use std::f32::consts::{PI, TAU};
        let yaw = std::mem::take(&mut self.yaw);
        self.facing += (yaw + PI).rem_euclid(TAU) - PI;
    }

    /// Opens in the start room (spec 3.2.8): at the wall opposite the bikes,
    /// where its list is; `fly`: with the flight at the app's start.
    pub fn at_home(&mut self, layout: &Layout, fly: bool) {
        self.cam = CameraMachine::new(View::Home, self.pose(layout));
        self.page = None;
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
        self.close_page();
        self.caption = None;
        self.plus = false;
        self.focus = self.stand;
        self.go_for(view, layout, camera::TURN_S);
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

    /// Where the focus mark of a room item is: on it, for the bike on the
    /// stand over its top tube, where it hides nothing of it.
    pub fn room_mark(&self, ctx: &Ctx, item: RoomItem) -> Option<Vec3> {
        if item == RoomItem::Bike(self.stand) {
            return Some(ctx.layout.stand_bike.0 + Vec3::Y * 1.03);
        }
        Self::room_item_pos(ctx, item)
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

    /// The room's item nearest the window's middle.
    fn nearest_middle(&self, ctx: &Ctx) -> Option<RoomItem> {
        let mid = ctx.size / 2.0;
        self.room_items(ctx)
            .into_iter()
            .filter_map(|(it, p)| p.map(|p| (it, p.distance(mid))))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(it, _)| it)
    }

    /// The whole room without the panel (*Room*).
    pub fn go_room(&mut self, layout: &Layout) {
        self.caption = None;
        self.close_page();
        self.focus = self.stand;
        self.plus = false;
        self.go_for(View::Overview, layout, camera::FLY_S);
    }

    /// Whether the garage door's "Go Ride! 🚴🏻" shows (spec 4C *Go
    /// Ride*): in the room without the panel, and only with a ride behind
    /// the scene (not opened from the account page).
    pub fn shows_go_ride(&self) -> bool {
        self.view() == View::Overview
            && !self.cam.flying_in()
            && self.page.is_none()
            && !self.page_back
    }

    /// Where the "Go Ride! 🚴🏻" sign is on the window, or `None` if hidden.
    pub fn go_ride_spot(&self, ctx: &Ctx) -> Option<Vec2> {
        self.shows_go_ride()
            .then(|| go_ride_point(&self.pose(ctx.layout), ctx.layout, ctx.size))
    }

    /// Moves the room's focus to the nearest item in `dir` (on the window,
    /// as the camera is turned now); the door's "Go Ride! 🚴🏻" is the
    /// topmost of them.
    fn room_step(&mut self, ctx: &Ctx, dir: Dir) {
        // Up still reaches the door from the top room item, even if its
        // sign is drawn over the floor. Down returns to that same item.
        let vertical = matches!(dir, Dir::Up | Dir::Down);
        if self.go_ride_focus && vertical {
            self.go_ride_focus = dir == Dir::Up;
            return;
        }
        let items = self.room_items(ctx);
        let mut points: Vec<Option<Vec2>> = items.iter().map(|(_, p)| *p).collect();
        let door = self.go_ride_spot(ctx).map(|at| {
            points.push((!vertical).then_some(at));
            points.len() - 1
        });
        let cur = self.room_sel.or_else(|| self.nearest_middle(ctx));
        let from = door
            .filter(|_| self.go_ride_focus)
            .or_else(|| items.iter().position(|(it, _)| Some(*it) == cur));
        let Some(from) = from else {
            self.room_sel = self.nearest_middle(ctx);
            return;
        };
        let next = nav::next_in_direction(&points, from, dir)
            .or(door.filter(|d| dir == Dir::Up && *d != from));
        let Some(next) = next else { return };
        self.go_ride_focus = Some(next) == door;
        if self.go_ride_focus {
            self.room_sel = cur;
            return;
        }
        self.room_sel = Some(items[next].0);
        if let Some(RoomItem::Bike(i)) = self.room_sel {
            self.focus = i;
        }
        self.plus = self.room_sel == Some(RoomItem::Plus);
    }

    /// Selects a room item (a click, a tap, Enter / A on the focus): a bike
    /// of the wall goes onto the stand, and what the item is about opens in
    /// the panel.
    fn select_room(&mut self, item: RoomItem, ctx: &Ctx) {
        self.plus = false;
        match item {
            // (Signed out or offline it stays on its hook, as on *My bikes*,
            // whose box says why.)
            RoomItem::Bike(i) if i != self.stand && ctx.access != Access::Open => {
                self.open_row(RowId::MyBikes, Some(GroupId::Bikes), ctx);
                let id = self.bikes.get(i).cloned().unwrap_or_default();
                self.press_named(&id, ctx);
            }
            RoomItem::Bike(i) => {
                self.open_tab(Tab::Bike);
                self.start_swap(i, ctx.layout);
            }
            RoomItem::Plus | RoomItem::Bench => self.open_my_bikes(ctx),
            RoomItem::Mirror => self.open_tab(Tab::Clothes),
            RoomItem::PhotoWall => self.go_for(View::PhotoWall, ctx.layout, camera::FLY_S),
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
            // (A script's way to somewhere else.)
            (
                _,
                Act::Room | Act::PhotoWall | Act::OpenRow(..) | Act::OpenTab(_) | Act::Catalogue,
            ) => false,
            (View::PhotoWall | View::Photo(_), _) => true,
            _ => false,
        }
    }

    pub(super) fn stand_bike<'g>(&self, g: &'g Garage) -> Option<&'g Bike> {
        g.bike(self.bikes.get(self.stand)?)
    }

    /// Advances time: the camera move, the orbit's inertia, the swap.
    pub fn tick(&mut self, dt: f32) -> Vec<Out> {
        self.cam.update(dt);
        // The rider turns to how the open page shows them.
        if let Some(shot) = self.view().shot().filter(|s| s.of_the_rider()) {
            let step = TURN_RAD_S * dt;
            self.facing += (shot.yaw() - self.facing).clamp(-step, step);
        }
        self.orbit.update(dt);
        self.tick_page(dt);
        let mut out = std::mem::take(&mut self.later);
        if let Some(s) = &mut self.swap {
            s.t += dt;
            if s.t >= SWAP_S {
                let to = s.to;
                self.swap = None;
                // The focus goes to the new stand bike once the camera stops.
                self.room_sel = None;
                self.stand = to;
                self.focus = to;
                self.changed = true;
                out.push(Out::Line(format!("bikes.select {}", self.bikes[to])));
                if std::mem::take(&mut self.ride_after_swap) {
                    let ride = self.go_ride();
                    out.append(&mut self.later);
                    out.extend(ride);
                }
            }
        }
        out
    }

    pub(super) fn start_swap(&mut self, to: usize, layout: &Layout) {
        if to == self.stand || to >= self.bikes.len() {
            return;
        }
        self.swap = Some(Swap {
            from: self.stand,
            to,
            t: 0.0,
        });
        self.go(View::Overview, layout);
        if let Some(o) = &mut self.page {
            o.preview = None;
        }
    }

    /// *My bikes* with *New bike* unfolded: the bench and the "+" hook (one
    /// way to buy a bike, 4T).
    fn open_my_bikes(&mut self, ctx: &Ctx) {
        self.open_row(RowId::MyBikes, Some(GroupId::NewBike), ctx);
    }

    /// Where the parts of the stand's bike are on the window (`None`:
    /// behind the camera).
    pub fn part_points(&self, ctx: &Ctx) -> Vec<Option<Vec2>> {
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
            self.side = ocw_render::workshop_page::side_share(ctx.size);
        }
        self.follow_payment(ctx);
        // While the account answers no question is open: one that stayed open
        // under the wait would pay a second time with the next *Yes*.
        if ctx.waiting
            && let Some(o) = &mut self.page
            && o.ask.take().is_some()
        {
            o.mark = Target::Buy;
        }
        let mut out = Vec::new();
        // With an account: the question was answered in this frame, and what
        // came with it was meant for it.
        let mut answered = false;
        for a in acts {
            if answered
                && matches!(
                    a,
                    Act::Action
                        | Act::Confirm
                        | Act::Press(Target::Buy | Target::Sell | Target::Yes)
                )
            {
                continue;
            }
            if self.swap.is_some() {
                // The swap plays out; input waits, and *Go Ride!* is kept.
                if matches!(a, Act::GoRide | Act::Press(Target::GoRide)) {
                    self.ride_after_swap = !self.page_back;
                }
                continue;
            }
            // Any input ends the fly-in (a hover does not).
            if self.cam.flying_in() && !matches!(a, Act::Point(_)) {
                self.cam.finish();
            }
            let asked = self.page.as_ref().is_some_and(|o| o.ask.is_some());
            let o = self.act(*a, ctx);
            answered |= asked && !ctx.undo && !self.later.is_empty();
            out.append(&mut self.later);
            out.extend(o);
        }
        // The hooks follow the garage (a bike bought or sold at the bench).
        self.sync_bikes(ctx.garage);
        // The room's focus: the stand's bike once the camera stopped, else
        // the item nearest the middle (where the keys and the pad start).
        if turns_freely(self.view()) && self.page.is_none() {
            if !self.cam.moving() && self.room_sel.is_none() {
                let own = RoomItem::Bike(self.stand);
                let items = self.room_items(ctx);
                self.room_sel = Some(own)
                    .filter(|it| items.iter().any(|(i, p)| i == it && p.is_some()))
                    .or_else(|| self.nearest_middle(ctx));
            }
        } else {
            self.room_sel = None;
        }
        // The panel follows the garage (after a purchase …).
        self.follow_page(ctx);
        out
    }

    /// The hooks after the garage changed (spec 4D): a bike bought hangs on
    /// a new hook at the end of the row (where the "+" was), a sold one's
    /// hook goes; the stand keeps its bike (the garage's active one if its
    /// own was sold).
    fn sync_bikes(&mut self, g: &Garage) {
        let ids: Vec<String> = g.bikes.iter().map(|b| b.id.clone()).collect();
        if ids == self.bikes || self.swap.is_some() {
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
        list.extend(new);
        self.bikes = list;
        let at = |id: &Option<String>| {
            id.as_ref()
                .and_then(|i| self.bikes.iter().position(|b| b == i))
        };
        self.stand = at(&on_stand)
            .or_else(|| self.bikes.iter().position(|b| *b == g.active))
            .unwrap_or(0);
        self.focus = at(&focused).unwrap_or(self.stand);
    }

    /// The garage's active bike changed outside the scene (the start room,
    /// spec 3.2.8; the account's garage), or the account did not take the one
    /// put on the stand: the active one is on it, as it is the one ridden. A
    /// running swap ends by itself.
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
        }
    }

    /// The garage door's "Go Ride! 🚴🏻" (spec 4C *Go Ride*): leaves the
    /// workshop as Back from the overview does – the changes applied – but
    /// into the ride, not the menu.
    pub fn go_ride(&mut self) -> Option<Out> {
        self.close_page();
        self.go_ride_focus = false;
        self.leave(Some(GO_RIDE_THEN.into()))
    }

    pub(super) fn leave(&mut self, then: Option<String>) -> Option<Out> {
        Some(Out::Leave {
            apply: self.changed,
            then,
        })
    }

    /// `at` hits nothing beside an open page: no part of the body or the
    /// bike, not the panel (a tap there goes back to the list when the page
    /// has the way back, [`Self::page_back`]).
    fn beside(&self, ctx: &Ctx, at: Vec2) -> bool {
        let page = |o: &Open| o.row.is_some() && o.ask.is_none();
        !self.on_panel(ctx, at)
            && self.page.as_ref().is_some_and(page)
            && match self.view().shot() {
                Some(s) if s.of_the_rider() => self.rider_hit(ctx, at).is_none(),
                Some(_) => self.bike_hit(ctx, at).is_none(),
                None => false,
            }
    }

    fn act(&mut self, a: Act, ctx: &Ctx) -> Option<Out> {
        let l = ctx.layout;
        // Backspace takes a digit of the race number away; everywhere else
        // it goes back.
        let a = match a {
            Act::Erase if !self.panel_shows() => Act::Back,
            a => a,
        };
        // A tap on the door's "Go Ride! 🚴🏻" sign that its own click missed.
        if let Act::Activate(at) = a
            && self.shows_go_ride()
            && go_ride_hit(&self.pose(l), l, ctx.size, at)
        {
            return self.go_ride();
        }
        if a == Act::GoRide {
            return if self.page_back { None } else { self.go_ride() };
        }
        // At the start room's wall the list has the input: only a way into
        // the workshop (a script's) moves, and what the script does there.
        if self.view().at_wall()
            && self.page.is_none()
            && !matches!(
                a,
                Act::Room | Act::PhotoWall | Act::OpenRow(..) | Act::OpenTab(_) | Act::Catalogue
            )
        {
            return None;
        }
        // The page has the way back: a tap beside everything goes back a
        // step.
        if self.page_back
            && let Act::Activate(at) = a
            && !self.cam.moving()
            && self.beside(ctx, at)
        {
            return self.act(Act::Back, ctx);
        }
        if a == Act::ResetView {
            self.orbit = Orbit::default();
            self.room_zoom = 1.0;
            self.room_turn = Vec2::ZERO;
            self.yaw = 0.0;
            return None;
        }
        // The open panel (4T).
        if self.page_act(a, ctx) {
            return None;
        }
        if self.photo_act(a, ctx) {
            return None;
        }
        match a {
            Act::PhotoWall => {
                self.close_page();
                self.go_for(View::PhotoWall, l, camera::FLY_S);
            }
            Act::Room => self.go_room(l),
            Act::Catalogue | Act::OpenRow(..) | Act::OpenTab(_) => {
                match a {
                    Act::OpenRow(row, group) => self.open_row(row, group, ctx),
                    Act::OpenTab(tab) => self.open_tab(tab),
                    _ => self.open_my_bikes(ctx),
                }
                // Off the bike: the panel shows again.
                if self.trying_on() {
                    self.go(View::List(self.shot(ctx)), l);
                }
            }
            // A drag turns the room freely, and the rider on the bike.
            Act::Orbit(d, _) if turns_freely(self.view()) => {
                self.room_turn.x += d.x;
                self.room_turn.y = (self.room_turn.y + d.y).clamp(ROOM_PITCH.0, ROOM_PITCH.1);
            }
            Act::Orbit(d, _) if self.trying_on() => self.yaw += d.x,
            // A pinch, the wheel, + / −.
            Act::Zoom(z) => {
                self.room_zoom = (self.room_zoom * 0.88f32.powf(z)).clamp(ROOM_ZOOM.0, ROOM_ZOOM.1);
            }
            Act::Back | Act::BackButton => match self.view() {
                // Off the bike again.
                View::TryOn => self.go(View::List(Shot::Body), l),
                View::PhotoWall | View::Photo(_) => self.go(View::Overview, l),
                _ => self.open_tab(self.tab),
            },
            // The room: the arrows, the left stick and the D-pad move the
            // focus to the nearest item that way (as the camera is turned
            // now), Enter / A selects it.
            Act::Left | Act::Right | Act::Up | Act::Down if turns_freely(self.view()) => {
                let dir = match a {
                    Act::Left => Dir::Left,
                    Act::Right => Dir::Right,
                    Act::Up => Dir::Up,
                    _ => Dir::Down,
                };
                self.room_step(ctx, dir);
            }
            Act::Confirm if turns_freely(self.view()) => {
                if self.go_ride_focus {
                    return self.go_ride();
                }
                if let Some(item) = self.room_sel {
                    self.select_room(item, ctx);
                }
            }
            Act::Point(at) if turns_freely(self.view()) => {
                if let Some(it) = self.room_item_at(ctx, at) {
                    self.room_sel = Some(it);
                    self.go_ride_focus = false;
                    self.plus = it == RoomItem::Plus;
                    if let RoomItem::Bike(i) = it {
                        self.focus = i;
                    }
                }
            }
            Act::Activate(at) if turns_freely(self.view()) => {
                if let Some(it) = self.room_item_at(ctx, at) {
                    self.select_room(it, ctx);
                }
            }
            _ => {}
        }
        None
    }

    fn plus_rect(&self, ctx: &Ctx) -> Option<Rect> {
        let h = ctx.layout.hooks.last()?;
        self.zone_rect(ctx, h.bike.0, Vec3::new(0.4, 0.6, 0.3))
    }

    /// The parts' models and paint to show on the stand bike: what is on
    /// it, with what is tried on in its slot.
    pub fn stand_look(&self, ctx: &Ctx) -> (Vec<String>, Option<Rgb>) {
        if let Some((_, models, paint)) = self.new_on_stand(ctx) {
            return (models, paint);
        }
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
        let part = |id: &str| ctx.cat.get(id).filter(|p| !p.slot.is_kit());
        let tried = match self.page.as_ref().and_then(Open::shown) {
            Some(What::Paint(c)) => {
                paint = *c;
                None
            }
            Some(What::Part(id)) => part(id),
            Some(What::Item(i)) => (ctx.garage.item(*i))
                .and_then(|i| part(&i.part))
                .filter(|p| p.slot != Slot::Frame && super::wallet::fits(p, bike)),
            Some(What::GearSetsCrank) => self.gear_sets_crank(ctx),
            _ => None,
        };
        if let Some(part) = tried {
            models.retain(|(s, _)| *s != part.slot);
            models.push((part.slot, part.model.clone()));
        }
        (models.into_iter().map(|(_, m)| m).collect(), paint)
    }
}

fn inside(r: Rect, at: Vec2) -> bool {
    at.x >= r.0.x && at.x <= r.1.x && at.y >= r.0.y && at.y <= r.1.y
}

impl Workshop {
    /// The bike a rider looks at before it is theirs – a new one with the
    /// parts it comes with, or a spare frame with the basic ones – stands
    /// on the stand in place of their own.
    pub fn new_on_stand(&self, ctx: &Ctx) -> Option<(ProfileId, Vec<String>, Option<Rgb>)> {
        let open = self.page.as_ref()?;
        let (frame, extra) = match open.shown()? {
            What::NewBike(id) => {
                let f = ctx.cat.get(id)?;
                let with = if open.full_build {
                    super::bench::complete_build(ctx.cat, f)
                } else {
                    Vec::new()
                };
                (f, with)
            }
            What::SpareFrame(i) => (ctx.cat.get(&ctx.garage.item(*i)?.part)?, Vec::new()),
            _ => return None,
        };
        let profile = frame.profile?;
        let models = Slot::ALL
            .into_iter()
            .filter_map(|s| match s {
                Slot::Frame => Some(frame),
                s => (extra.iter().copied().find(|p| p.slot == s))
                    .or_else(|| ctx.cat.base(s, profile.bike())),
            })
            .map(|p| p.model.clone())
            .collect();
        let paint = ocw_assets::livery::default_paint(&frame.model);
        Some((profile, models, paint))
    }
}

/// The view a drag turns freely: the room.
pub fn turns_freely(v: View) -> bool {
    v == View::Overview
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
    use crate::workshop::pages;
    use crate::workshop::picker::Region;
    use crate::workshop::wallet::Wallet;
    use ocw_core::ProfileId;

    pub(crate) struct World {
        pub wallet: Wallet,
        pub layout: Layout,
        pub anchors: Vec<(Slot, Vec3)>,
        pub spots: Vec<Vec3>,
        pub look: ocw_core::RiderLook,
        pub size: Vec2,
        pub access: Access,
        pub undo: bool,
        pub offer: Option<(String, bool)>,
        pub refused: Option<String>,
        pub waiting: bool,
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
                look: ocw_core::RiderLook::default(),
                size: Vec2::new(1920.0, 1080.0),
                access: Access::Open,
                undo: true,
                offer: None,
                refused: None,
                waiting: false,
            }
        }

        pub fn ctx<'a>(&'a self, boxes: &'a [[Vec3; 8]]) -> Ctx<'a> {
            Ctx {
                cat: ocw_assets::shipped::catalogue(),
                garage: self.wallet.get("Ann").unwrap(),
                balance: self.wallet.balance("Ann"),
                layout: &self.layout,
                size: self.size,
                anchors: &self.anchors,
                boxes,
                character: self.look.character,
                look: self.look,
                weight_kg: 75.0,
                rider_spots: &self.spots,
                access: self.access,
                undo: self.undo,
                offer: self.offer.as_ref().map(|(s, u)| (s.as_str(), *u)),
                refused: self.refused.as_deref(),
                waiting: self.waiting,
                wallet: None,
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
            let ctx = self.ctx(&boxes);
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
            let ctx = self.ctx(&boxes);
            f(w, &ctx)
        }

        pub fn ctx_points(&self, w: &Workshop) -> (Vec<Option<Vec2>>, Vec<Option<Rect>>) {
            let boxes = self.boxes(w);
            let ctx = self.ctx(&boxes);
            (w.part_points(&ctx), w.bike_rects(&ctx))
        }
    }

    fn row(w: &Workshop) -> Option<RowId> {
        w.page.as_ref().and_then(|o| o.row)
    }

    fn tab(w: &Workshop) -> Option<Tab> {
        w.page.as_ref().map(|o| o.tab)
    }

    /// The workshop as it opens: at a tab's list.
    fn at_list(world: &World, t: Tab) -> Workshop {
        let mut w = world.open();
        w.at_panel(t, &world.layout);
        w
    }

    /// It opens at a tab's list with what that is about beside it; the
    /// camera is there at once.
    #[test]
    fn the_workshop_opens_at_its_panel() {
        let world = World::new();
        for (t, shot) in [
            (Tab::Bike, Shot::Bike),
            (Tab::Clothes, Shot::Body),
            (Tab::Rider, Shot::Body),
        ] {
            let mut w = at_list(&world, t);
            assert_eq!((tab(&w), row(&w)), (Some(t), None));
            assert_eq!(w.view(), View::List(shot));
            world.step(&mut w, &[]);
            assert!(!w.cam.moving(), "{t:?}: nothing to fly to");
            assert_eq!(w.dressing(), t != Tab::Bike);
        }
    }

    /// The room's corners open what they are about; Back from the list
    /// leaves.
    #[test]
    fn the_rooms_corners_open_the_panel_and_back_leaves() {
        let world = World::new();
        let mut w = world.open();
        for (item, t, r) in [
            (RoomItem::Bench, Tab::Bike, Some(RowId::MyBikes)),
            (RoomItem::Plus, Tab::Bike, Some(RowId::MyBikes)),
            (RoomItem::Mirror, Tab::Clothes, None),
        ] {
            world.step(&mut w, &[Act::Room]);
            world.settle(&mut w);
            w.room_sel = Some(item);
            world.step(&mut w, &[Act::Confirm]);
            assert_eq!((tab(&w), row(&w)), (Some(t), r), "{item:?}");
            if r.is_some() {
                assert!(w.page.as_ref().unwrap().more, "{item:?}: the new bikes");
            }
        }
        let out = world.step(&mut w, &[Act::Back]);
        assert_eq!(
            out,
            vec![Out::Leave {
                apply: false,
                then: None
            }]
        );
    }
    /// Every slot of the old dressing room opens the page it is on, the camera
    /// at what the page is about: the head for the hair, the face, the glasses
    /// (the helmet hangs on its hook then, Q28; the glasses are off too
    /// where the face itself is chosen) and the helmet, the legs, the feet,
    /// the hands and the torso for theirs.
    #[test]
    fn every_dressing_room_slot_opens_its_page_with_the_camera_there() {
        use crate::workshop::picker::{CharSlot as C, MirrorSlot};
        let world = World::new();
        let mut w = at_list(&world, Tab::Clothes);
        for slot in MirrorSlot::ALL {
            if slot == MirrorSlot::TryOn {
                continue;
            }
            assert!(!w.helmet_off(), "{slot:?}: no page open");
            let (row, group) = pages::row_of_slot(slot);
            world.step(&mut w, &[Act::OpenRow(row, Some(group))]);
            let o = w.page.as_ref().unwrap();
            // (Without a cap or bought glasses there is nothing to choose.)
            if o.row.is_none() {
                assert!(o.said.is_some(), "{slot:?}: it says so");
                continue;
            }
            assert_eq!(o.row, Some(row), "{slot:?}");
            let glasses = matches!(
                slot,
                MirrorSlot::Char(C::Glasses | C::GlassesFrame) | MirrorSlot::Kit(Slot::Lens)
            );
            let face = matches!(
                row,
                RowId::Body | RowId::Face | RowId::Eyes | RowId::Hair | RowId::Beard
            );
            assert_eq!(w.bare_head(), (face || glasses, face), "{slot:?}");
            let shot = match w.view() {
                View::Page(s) => s,
                v => panic!("{slot:?}: {v:?}"),
            };
            let want = match slot {
                MirrorSlot::Kit(Slot::Shorts) => Shot::Legs,
                MirrorSlot::Kit(Slot::Socks | Slot::Shoes) => Shot::Feet,
                MirrorSlot::Kit(Slot::Gloves) => Shot::Hands,
                MirrorSlot::Kit(Slot::Jersey) | MirrorSlot::Pattern => Shot::Torso,
                MirrorSlot::Kit(Slot::Helmet | Slot::Lens)
                | MirrorSlot::Char(C::Glasses | C::Eyes | C::Beard | C::Face) => Shot::Head,
                MirrorSlot::Char(C::Hair | C::HairColour) => Shot::Hair,
                _ => shot,
            };
            assert_eq!(shot, want, "{slot:?}");
            world.settle(&mut w);
            // Back: the list, the whole rider.
            world.step(&mut w, &[Act::Back]);
            assert_eq!(w.page.as_ref().unwrap().row, None, "{slot:?}");
            assert_eq!(w.view(), View::List(Shot::Body), "{slot:?}");
            world.settle(&mut w);
        }
    }

    #[test]
    fn skin_choices_reveal_the_face_without_unequipping_the_rider() {
        use crate::workshop::picker::{CharSlot, MirrorSlot};
        use ocw_assets::rider::HELMET_OFF;
        let mut world = World::new();
        world.look.character.glasses = 1;
        let mut w = at_list(&world, Tab::Rider);
        let (row, group) = pages::row_of_slot(MirrorSlot::Char(CharSlot::Skin));
        let outfit = |w: &Workshop| world.with_ctx(w, |w, ctx| w.rider_look(ctx));
        let (dressed, kit) = outfit(&w);
        assert_eq!(dressed.character.glasses, 1);
        world.step(&mut w, &[Act::OpenRow(row, Some(group))]);
        world.settle(&mut w);
        assert_eq!(w.view(), View::Page(Shot::Body));
        let (bare, models) = outfit(&w);
        assert_eq!(bare.character.glasses, 0);
        assert!(models.iter().any(|name| name == HELMET_OFF));
        world.step(&mut w, &[Act::Back]);
        world.settle(&mut w);
        let (again, restored) = outfit(&w);
        assert_eq!(again.character.glasses, 1);
        assert_eq!(restored, kit);
    }

    /// A click or a tap anywhere on a part of the rider opens its page – the
    /// torso the jerseys, the legs the shorts, the feet the socks, the face
    /// the glasses – also while another page is open; the mouse over it marks
    /// its row in the list; a click on the panel is not the body's.
    #[test]
    fn a_click_on_the_body_opens_its_page() {
        let world = World::new();
        let mut w = at_list(&world, Tab::Clothes);
        let at = |w: &Workshop, r: Region| {
            let i = Region::ALL.iter().position(|x| *x == r).unwrap();
            world.with_ctx(w, |w, ctx| w.rider_points(ctx))[i].expect("on the screen")
        };
        // Hover on the legs marks them.
        let legs = at(&w, Region::Legs);
        world.step(&mut w, &[Act::Point(legs)]);
        let rows = world.with_ctx(&w, |w, ctx| w.panel_view(ctx).unwrap().list);
        let shorts = rows.iter().position(|r| r.name == RowId::Shorts.name());
        let mark = w.page.as_ref().unwrap().mark;
        assert_eq!((mark, row(&w)), (Target::Row(shorts.unwrap()), None));
        // The torso, a little off its middle.
        let torso = at(&w, Region::Torso) + Vec2::new(18.0, 30.0);
        world.step(&mut w, &[Act::Activate(torso)]);
        assert_eq!(row(&w), Some(RowId::Jersey));
        world.settle(&mut w);
        for (region, want) in [
            (Region::Legs, RowId::Shorts),
            (Region::Socks, RowId::Socks),
            (Region::Glasses, RowId::Glasses),
            (Region::Helmet, RowId::Helmet),
        ] {
            world.step(&mut w, &[Act::Back]);
            world.settle(&mut w);
            let p = at(&w, region);
            world.step(&mut w, &[Act::Activate(p)]);
            assert_eq!(row(&w), Some(want), "{region:?}");
            world.settle(&mut w);
        }
        // From the helmet's page straight to the glasses.
        let face = at(&w, Region::Glasses);
        assert!(face.x > 964.0, "right of the panel: {face}");
        world.step(&mut w, &[Act::Activate(face)]);
        assert_eq!(row(&w), Some(RowId::Glasses));
        // A click on the panel is the panel's.
        world.step(&mut w, &[Act::Activate(Vec2::new(300.0, 500.0))]);
        assert_eq!(row(&w), Some(RowId::Glasses));
    }

    #[test]
    fn changes_apply_only_when_leaving() {
        let world = World::new();
        let mut w = at_list(&world, Tab::Bike);
        // Nothing changed: leaving applies nothing.
        assert_eq!(
            world.step(&mut w, &[Act::Back]),
            vec![Out::Leave {
                apply: false,
                then: None
            }]
        );
        let mut w = at_list(&world, Tab::Bike);
        world.step(&mut w, &[Act::Room]);
        world.settle(&mut w);
        w.room_sel = Some(RoomItem::Bike(1));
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

    /// The page has the way back (`?open=`, the user 2026-12-01): Back
    /// never leaves the workshop, a tap beside everything goes from the page
    /// to the list and no further, a tap on a part still opens it; *Room*'s
    /// Back is the panel.
    #[test]
    fn with_the_page_back_a_tap_beside_goes_back_and_nothing_leaves() {
        let world = World::new();
        for (t, shot) in [(Tab::Bike, Shot::Bike), (Tab::Clothes, Shot::Body)] {
            let mut w = at_list(&world, t);
            w.page_back = true;
            let back = [Act::Back, Act::BackButton];
            assert!(world.step(&mut w, &back).is_empty());
            assert_eq!(tab(&w), Some(t), "the list stays");
            world.settle(&mut w);
            let at = world.with_ctx(&w, |w, ctx| {
                // (The tyres; the jersey.)
                let at = match t {
                    Tab::Bike => w.part_points(ctx)[2],
                    _ => w.rider_points(ctx)[7],
                };
                at.unwrap()
            });
            world.step(&mut w, &[Act::Activate(at)]);
            assert!(row(&w).is_some());
            world.settle(&mut w);
            // A tap on the panel is the panel's; beside it the list again.
            world.step(&mut w, &[Act::Activate(Vec2::new(30.0, 1000.0))]);
            assert!(row(&w).is_some());
            let beside = Vec2::new(1910.0, 1070.0);
            world.step(&mut w, &[Act::Activate(beside)]);
            assert_eq!((tab(&w), row(&w)), (Some(t), None));
            world.settle(&mut w);
            assert!(world.step(&mut w, &[Act::Activate(beside)]).is_empty());
            assert_eq!((tab(&w), w.view()), (Some(t), View::List(shot)));
            world.step(&mut w, &[Act::Room]);
            world.settle(&mut w);
            assert!(world.step(&mut w, &[Act::Back]).is_empty());
            assert_eq!(tab(&w), Some(t));
            // Without the page's Back the list's Back leaves.
            w.page_back = false;
            assert!(!world.step(&mut w, &[Act::Back]).is_empty());
        }
    }
    /// Pinch in the room and beside the panel (the user, 2026-12-01:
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
        // Beside the panel too; another view starts at 1.
        world.step(&mut w, &[Act::OpenTab(Tab::Clothes)]);
        world.settle(&mut w);
        let wide = w.pose(&world.layout).fov;
        world.step(&mut w, &[Act::Zoom(1.0)]);
        assert!(w.pose(&world.layout).fov < 0.95 * wide, "closer");
        world.step(&mut w, &[Act::Room]);
        assert_eq!(w.room_zoom, 1.0, "another view starts unzoomed");
    }

    /// Navigation (the user, 2026-12-01: "with touch gestures we can
    /// swirl around the camera. clicking then on something makes the
    /// camera fly there"): a drag turns the room view, the eye stays in
    /// the room; a tap on the bench opens *My bikes*, the camera flies to
    /// the bike.
    #[test]
    fn a_drag_turns_the_room_and_a_tap_opens_what_is_there() {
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
        // A tap on the bench.
        let bench = world.with_ctx(&w, |w, ctx| {
            Workshop::room_item_pos(ctx, RoomItem::Bench)
                .and_then(|p| w.pose(ctx.layout).to_screen(ctx.size, p))
        });
        if let Some(at) = bench {
            world.step(&mut w, &[Act::Activate(at)]);
            assert_eq!(row(&w), Some(RowId::MyBikes));
            assert!(w.cam.moving());
            let mut frames = 0;
            while w.cam.moving() {
                world.step(&mut w, &[]);
                frames += 1;
            }
            assert!((30..=40).contains(&frames), "about 0.6 s: {frames}");
            assert_eq!(w.room_turn, Vec2::ZERO, "the bike's own view");
        }
    }

    /// The keys and the pad (the user, 2026-12-01: "selecting the focused
    /// items by navigating with cursor keys or left gamepad stick"): the
    /// arrows move the focus to the nearest item that way, also after the
    /// camera turned.
    #[test]
    fn the_arrows_move_the_focus_as_the_room_is_seen() {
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
    }

    /// Every view of the workshop but the photo wall's (its own test).
    fn every_view(world: &World) -> Vec<View> {
        let mut shots = vec![
            Shot::Bike,
            Shot::Body,
            Shot::Torso,
            Shot::Back,
            Shot::Hands,
            Shot::Legs,
            Shot::Feet,
            Shot::Head,
            Shot::Hair,
        ];
        shots.extend(world.anchors.iter().map(|(_, a)| Shot::Part(*a)));
        let mut views = vec![View::Overview, View::TryOn];
        views.extend(shots.iter().copied().map(View::Page));
        views.extend([Shot::Bike, Shot::Body].map(View::List));
        views
    }

    /// 4P W-P1 (the black wall): in every view, the bike turned all round
    /// (every 15°), high and low, near and far, the eye is at least 0.3 m
    /// inside the walls, the floor, the ceiling and the front wall, and a
    /// drag keeps turning without a jump.
    #[test]
    fn every_view_and_the_orbit_keep_the_eye_inside_the_room() {
        use crate::workshop::camera::{MAX_PITCH, MIN_PITCH};
        let world = World::new();
        let mut w = world.open();
        let (lo, hi) = world.layout.camera_box();
        let tol = Vec3::splat(1e-3);
        let inside = |e: Vec3| e.cmpge(lo - tol).all() && e.cmple(hi + tol).all();
        let views = every_view(&world);
        for v in views {
            for yaw in 0..24 {
                for pitch in [MIN_PITCH, 0.0, 0.6, MAX_PITCH] {
                    for zoom in [ROOM_ZOOM.0, 1.0, ROOM_ZOOM.1] {
                        w.orbit.yaw = yaw as f32 * std::f32::consts::PI / 12.0;
                        w.orbit.pitch = pitch;
                        w.room_zoom = zoom;
                        w.cam = CameraMachine::new(v, w.pose(&world.layout));
                        let e = w.pose(&world.layout).eye;
                        assert!(inside(e), "{v:?} yaw {yaw} pitch {pitch} zoom {zoom}: {e}");
                    }
                }
            }
        }
        // Turning the bike all the way round by small steps moves the eye by
        // small steps (no jump where the room holds it).
        w.at_panel(Tab::Bike, &world.layout);
        w.room_zoom = ROOM_ZOOM.1;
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
    }

    /// 4P W-P1, the user's view: the bike turned round (yaw 180°
    /// and about it, near and far, low and high) – every pixel of a 64 × 36
    /// grid over the window sees a surface of the room's shell (the floor,
    /// the walls, the ceiling, the front wall with its doors), so no pixel
    /// shows the camera's clear colour (#1F1C1A, the black wall). A ray cast
    /// through the room the renderer draws (`room_merged`), as the GPU
    /// would rasterise it; the real renderer's picture is checked by the
    /// screenshot run (`scripts/workshop-front-check.py`).
    #[test]
    fn the_bike_turned_round_shows_no_clear_colour() {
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
        for (yaw, pitch, zoom) in [
            (180.0f32, 0.18, 1.0),
            (180.0, 0.18, ROOM_ZOOM.1),
            (150.0, 0.5, ROOM_ZOOM.1),
            (210.0, -0.1, 1.2),
            (180.0, 1.2, ROOM_ZOOM.1),
        ] {
            w.at_panel(Tab::Bike, &world.layout);
            w.orbit.yaw = yaw.to_radians();
            w.orbit.pitch = pitch;
            w.room_zoom = zoom;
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
                        "yaw {yaw}° pitch {pitch} zoom {zoom}: pixel ({px}, {py}) sees the clear colour"
                    );
                }
            }
        }
    }

    /// 4P W-P2 / W-P7, the line of sight: for every view, and the bike
    /// turned every 15° at every 10° of pitch, near and far,
    /// the lines from the eye to the stand bike's box
    /// corners, every part hotspot, every body hotspot and the rider's head
    /// pass no decoration item of a fully decorated room (worlds, medals,
    /// trophies, 15 photos, 8 jerseys).
    #[test]
    fn no_decoration_stands_in_any_line_of_sight() {
        use crate::workshop::camera::{MAX_PITCH, MIN_PITCH};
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
        let views = every_view(&world);
        let mut eyes: Vec<(String, Vec3)> = Vec::new();
        for v in views {
            w.cam = CameraMachine::new(v, w.pose(&world.layout));
            eyes.push((format!("{v:?}"), w.pose(&world.layout).eye));
        }
        let mut pitch = MIN_PITCH;
        while pitch <= MAX_PITCH + 1e-4 {
            for k in 0..24 {
                for zoom in [ROOM_ZOOM.0, 1.0, ROOM_ZOOM.1] {
                    w.at_panel(Tab::Bike, &world.layout);
                    w.orbit.yaw = k as f32 * std::f32::consts::PI / 12.0;
                    w.orbit.pitch = pitch;
                    w.room_zoom = zoom;
                    eyes.push((
                        format!("Bike {k} {pitch:.2} {zoom}"),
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
            w.cam = CameraMachine::new(v, w.pose(&world.layout));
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

    /// `?open=mirror` in the browser: the fly-in, the clothes by script, a
    /// page opened and closed – the camera comes to rest every time.
    #[test]
    fn the_clothes_come_to_rest_after_the_fly_in() {
        let world = World::new();
        let mut w = at_list(&world, Tab::Bike);
        w.page_back = true;
        w.fly_in(&world.layout);
        world.step(&mut w, &[]);
        world.step(&mut w, &[Act::OpenTab(Tab::Clothes)]);
        for (act, view) in [
            (None, View::List(Shot::Body)),
            (
                Some(Act::OpenRow(RowId::Shorts, None)),
                View::Page(Shot::Legs),
            ),
            (Some(Act::Back), View::List(Shot::Body)),
        ] {
            world.step(&mut w, act.as_slice());
            world.settle(&mut w);
            assert_eq!(w.view(), view);
            assert!(!w.cam.moving(), "at rest: {view:?}");
        }
    }
    /// Selected, the camera flies to the item (the user, 2026-12-01:
    /// "and when selected, have the camera fly there"): a part of the bike
    /// and a part of the rider in the middle of what the panel leaves free –
    /// right of it, on an upright window above it.
    #[test]
    fn a_page_shows_its_item_beside_the_panel() {
        let mut world = World::new();
        let mut w = at_list(&world, Tab::Bike);
        let wheels = (world.anchors.iter())
            .position(|(s, _)| *s == Slot::Wheels)
            .unwrap();
        let (pts, _) = world.ctx_points(&w);
        world.step(&mut w, &[Act::Activate(pts[wheels].unwrap())]);
        world.settle(&mut w);
        let rear = world.anchors.iter().find(|a| a.0 == Slot::Cassette);
        let anchor = pages::front_hub(world.anchors[wheels].1, rear.unwrap().1);
        let legs = Vec3::new(0.0, 0.0, 0.0) + world.layout.mirror_rider().0;
        for (size, mid) in [
            (Vec2::new(1920.0, 1080.0), Vec2::new(0.502, 0.0)),
            (Vec2::new(390.0, 844.0), Vec2::new(0.0, 0.62)),
        ] {
            world.size = size;
            world.step(&mut w, &[Act::OpenRow(RowId::Wheels, None)]);
            world.settle(&mut w);
            assert_eq!(w.view(), View::Page(Shot::Part(anchor)));
            let n = (w.pose(&world.layout).project(size.x / size.y, anchor)).unwrap();
            assert!((n - mid).length() < 0.02, "{size}: {n} not at {mid}");
            // The whole rider, helmet and shoes, is in the free area: right
            // of the list, which is all there is of the panel then.
            world.step(&mut w, &[Act::OpenTab(Tab::Clothes)]);
            world.settle(&mut w);
            for y in [0.0, 1.85] {
                let n = (w.pose(&world.layout))
                    .project(size.x / size.y, legs + Vec3::Y * y)
                    .unwrap();
                let free = if size.y > size.x {
                    0.0
                } else {
                    270.0 / 720.0 * 9.0 / 16.0
                };
                assert!((n.x - free).abs() < 0.03, "{size}: {n} beside the list");
                let low = if size.y > size.x { 0.24 } else { -1.0 };
                assert!(n.y < 1.0 && n.y > low, "{size}: {y} m at {n}");
            }
            // The rider's legs: their middle there, turned by a drag.
            world.step(&mut w, &[Act::OpenRow(RowId::Shorts, None)]);
            world.settle(&mut w);
            let at = legs + Vec3::Y * 0.8;
            let n = (w.pose(&world.layout).project(size.x / size.y, at)).unwrap();
            assert!((n.x - mid.x).abs() < 0.03, "{size}: {n}");
            let yaw = w.rider_yaw();
            world.step(&mut w, &[Act::Orbit(Vec2::new(0.4, 0.0), 0.0)]);
            assert!((w.rider_yaw() - yaw - 0.4).abs() < 1e-5);
            world.step(&mut w, &[Act::ResetView]);
            assert!((w.rider_yaw() - yaw).abs() < 1e-5);
        }
        world.size = SIZES[0];
        world.step(&mut w, &[Act::OpenRow(RowId::Wheels, None)]);
        world.settle(&mut w);
        world.step(&mut w, &[Act::Back]);
        world.settle(&mut w);
        assert_eq!(w.view(), View::List(Shot::Bike), "Back flies back");
    }

    /// The mouse over a part of the bike marks its row, a click opens it;
    /// a drag and the wheel only move the camera.
    #[test]
    fn a_click_on_the_bike_opens_its_parts_page() {
        let world = World::new();
        let mut w = at_list(&world, Tab::Bike);
        let (pts, _) = world.ctx_points(&w);
        let tyres = (world.anchors.iter())
            .position(|(s, _)| *s == Slot::Tyres)
            .unwrap();
        let at = pts[tyres].unwrap() + Vec2::new(5.0, 0.0);
        let (want, _) = pages::row_of_part(Slot::Tyres);
        world.step(&mut w, &[Act::Point(at)]);
        let rows = world.with_ctx(&w, |w, ctx| w.panel_view(ctx).unwrap().list);
        let i = rows.iter().position(|r| r.name == want.name()).unwrap();
        assert_eq!(w.page.as_ref().unwrap().mark, Target::Row(i));
        assert_eq!(row(&w), None, "only marked");
        world.step(&mut w, &[Act::Activate(at)]);
        assert_eq!(row(&w), Some(want));
        assert!(matches!(w.view(), View::Page(_)));
        world.step(&mut w, &[Act::Back]);
        assert_eq!(w.view(), View::List(Shot::Bike));
        let before = w.orbit;
        world.step(
            &mut w,
            &[Act::Orbit(Vec2::new(0.2, 0.1), 0.0), Act::Zoom(1.0)],
        );
        assert!(w.orbit.yaw > before.yaw && w.room_zoom < 1.0);
        world.step(&mut w, &[Act::ResetView]);
        assert_eq!((w.orbit, w.room_zoom), (Orbit::default(), 1.0));
    }

    /// The bench (spec 4D) opens *My bikes* with the new
    /// ones; a frameset is pressed, then bought as a new bike, which hangs
    /// on a new hook where the "+" was; the "+" opens the same page.
    #[test]
    fn the_bench_buys_a_bike_onto_a_new_hook() {
        let mut world = World::new();
        world.wallet.grant("Ann", 5_000);
        let mut w = world.open();
        world.step(&mut w, &[Act::Catalogue]);
        let named = |w: &Workshop, n: &str| {
            world_ctx(&world, w, |w, ctx| w.target_named(ctx, n)).unwrap_or_else(|| panic!("{n}"))
        };
        let t = named(&w, "frame.road.upper");
        assert!(world.step(&mut w, &[Act::Press(t)]).is_empty());
        let out = world.step(&mut w, &[Act::Action, Act::Press(Target::Yes)]);
        assert_eq!(out, vec![Out::Line("bikes.buy frame.road.upper".into())]);
        // The app runs the line: the garage has the bike, the wall a hook.
        let cat = ocw_assets::shipped::catalogue();
        let mut world = world;
        (world.wallet)
            .buy_bike(cat, "Ann", "frame.road.upper", &[])
            .unwrap();
        world.step(&mut w, &[]);
        assert_eq!(w.bikes.len(), 8);
        assert_eq!(w.bikes[7], "road-2");
        assert_eq!(w.stand, 0, "the stand keeps its bike");
        // The "+" hook opens the same page.
        world.step(&mut w, &[Act::Room]);
        world.settle(&mut w);
        w.room_sel = Some(RoomItem::Plus);
        world.step(&mut w, &[Act::Confirm]);
        let o = w.page.as_ref().unwrap();
        assert_eq!((o.row, o.more), (Some(RowId::MyBikes), true));
        // Selling it frees the hook: it goes on the stand first.
        let t = world_ctx(&world, &w, |w, ctx| w.target_named(ctx, "road-2")).unwrap();
        world.step(&mut w, &[Act::Press(t)]);
        let out = world.settle(&mut w);
        assert_eq!(out, vec![Out::Line("bikes.select road-2".into())]);
        world.wallet.select("Ann", "road-2").unwrap();
        world.step(&mut w, &[Act::Press(Target::Sell)]);
        let mark = w.page.as_ref().unwrap().mark;
        assert_eq!(mark, Target::No, "selling asks, keeping it is marked");
        let out = world.step(&mut w, &[Act::Press(Target::Yes)]);
        assert_eq!(out, vec![Out::Line("bikes.sell road-2".into())]);
        world.wallet.sell_bike("Ann", "road-2").unwrap();
        world.step(&mut w, &[]);
        assert_eq!(w.bikes.len(), 7);
    }

    fn world_ctx<T>(world: &World, w: &Workshop, f: impl FnOnce(&Workshop, &Ctx) -> T) -> T {
        world.with_ctx(w, f)
    }

    /// Regression (the pictures of stage 4, 2026-12-29: "Time trial",
    /// "Gravel" and "Stand" on the bike on the stand, "Go Ride!" on the
    /// first bike of the wall): in *Room* no sign lies on a bike it is not
    /// of, at every window's shape.
    #[test]
    fn the_rooms_signs_hide_no_bike() {
        let mut world = World::new();
        let mut w = world.open();
        world.settle(&mut w);
        for size in [
            Vec2::new(1280.0, 720.0),
            Vec2::new(1920.0, 1080.0),
            Vec2::new(844.0, 390.0),
            Vec2::new(390.0, 844.0),
        ] {
            world.size = size;
            w.aspect = size.x / size.y;
            let boxes = world.boxes(&w);
            let ctx = world.ctx(&boxes);
            let bikes = w.bike_rects(&ctx);
            let pose = w.pose(ctx.layout);
            let on = |p: Vec3| pose.to_screen(size, p).expect("in front");
            let (top, bottom) = bikes[w.stand].expect("in sight");
            for h in &ctx.layout.hooks {
                let sign = on(ocw_render::workshop::name_sign(h));
                assert!(sign.y + 14.0 < top.y, "{size}: {sign} {top}");
            }
            let go = go_ride_point(&pose, ctx.layout, size);
            let half = Vec2::new(100.0, 28.0);
            for (i, b) in bikes.iter().enumerate().filter(|(i, _)| *i != w.stand) {
                let Some((a, b)) = *b else { continue };
                let apart = (go - half).cmpgt(b).any() || (go + half).cmplt(a).any();
                assert!(apart, "{size}: bike {i} {a} {b}, the button {go}");
            }
            // The mark is over the top tube, between saddle and bar.
            let mark = on(w.room_mark(&ctx, RoomItem::Bike(w.stand)).unwrap());
            assert!(
                (mark.x - size.x * 0.5).abs() < size.x * 0.1,
                "{size}: {mark}"
            );
            assert!(mark.y < 0.5 * (top.y + bottom.y), "{size}: {mark}");
        }
    }

    #[test]
    fn up_to_the_door_and_down_to_the_same_item_in_a_tall_or_wide_room() {
        for size in [Vec2::new(390.0, 844.0), Vec2::new(1920.0, 1080.0)] {
            let mut world = World::new();
            world.size = size;
            let mut w = world.open();
            world.settle(&mut w);
            let mut item = None;
            for _ in 0..12 {
                item = world.with_ctx(&w, |w, ctx| w.room_sel.or_else(|| w.nearest_middle(ctx)));
                world.step(&mut w, &[Act::Up]);
                if w.go_ride_focus {
                    break;
                }
            }
            assert!(w.go_ride_focus, "{size:?}");
            let item = item.expect("the room item below the door");
            assert_eq!(w.room_sel, Some(item), "{size:?}");
            world.step(&mut w, &[Act::Up]);
            assert!(w.go_ride_focus, "{size:?}");
            world.step(&mut w, &[Act::Down]);
            assert!(!w.go_ride_focus, "{size:?}");
            assert_eq!(w.room_sel, Some(item), "{size:?}");
            world.step(&mut w, &[Act::Up]);
            assert!(w.go_ride_focus, "{size:?}");
        }
    }

    /// The garage door's "Go Ride! 🚴🏻" (the user, 2026-12-05: 'Add a new
    /// button on the garage door "Go Ride! 🚴🏻"'; spec 4C *Go Ride*):
    /// shown in the room without the panel, not from the account page; the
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
        // On an upright phone it is at the bottom, whatever the camera
        // sees: off every bike.
        let phone = Vec2::new(390.0, 844.0);
        let low = go_ride_point(&pose, &world.layout, phone);
        assert_eq!(low.x, phone.x / 2.0);
        assert!(low.y > phone.y - 60.0 && low.y + 28.0 < phone.y, "{low:?}");
        assert_eq!(
            world.step(&mut w, &[Act::Activate(at)]),
            ride,
            "a tap on it rides"
        );
        // Not beside the panel (its own *Go Ride!* is there), not from the
        // account page.
        let mut w = at_list(&world, Tab::Bike);
        world.settle(&mut w);
        assert!(!w.shows_go_ride());
        assert_eq!(world.step(&mut w, &[Act::Press(Target::GoRide)]), ride);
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
            size,
            anchors,
            ..world.ctx(boxes)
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

    /// Every category of the bike and of the rider is a press on it away
    /// (the user, 2026-12-17: "make sure that every category where the parts
    /// go … has a … selectable button"): the parts are in the picture beside
    /// the list, and a press on each opens its page.
    #[test]
    fn a_press_on_every_part_opens_its_page() {
        let world = World::new();
        let cat = ocw_assets::shipped::catalogue();
        let settle = |w: &mut Workshop, ctx: &Ctx| {
            for _ in 0..90 {
                w.update(&[], ctx);
                w.tick(1.0 / 60.0);
            }
        };
        for size in SIZES {
            let inside = |w: &Workshop, ctx: &Ctx, at: Option<Vec2>, what: &str| {
                let at = at.unwrap_or_else(|| panic!("{size}: {what} is behind"));
                let window = bevy::math::Rect::from_corners(Vec2::ZERO, size);
                assert!(window.contains(at), "{size}: {what} at {at}");
                assert!(!w.on_panel(ctx, at), "{size}: {what} under the panel: {at}");
                at
            };
            for p in ProfileId::ALL {
                let anchors = stand_anchors(&world, p);
                for s in ocw_assets::coverage::bike_categories(cat, p.bike()) {
                    assert!(anchors.iter().any(|a| a.0 == s), "{p:?}: no {s:?}");
                }
                let mut w = at_list(&world, Tab::Bike);
                let boxes = world.boxes(&w);
                let ctx = real_ctx(&world, &boxes, &anchors, size);
                settle(&mut w, &ctx);
                for (i, (slot, _)) in anchors.iter().enumerate() {
                    let what = format!("{p:?} {slot:?}");
                    let at = inside(&w, &ctx, w.part_points(&ctx)[i], &what);
                    w.update(&[Act::Activate(at)], &ctx);
                    assert_eq!(row(&w), Some(pages::row_of_part(*slot).0), "{size}: {what}");
                    w.update(&[Act::Back], &ctx);
                    settle(&mut w, &ctx);
                }
            }
            let mut w = at_list(&world, Tab::Clothes);
            let boxes = world.boxes(&w);
            let ctx = real_ctx(&world, &boxes, &world.anchors, size);
            settle(&mut w, &ctx);
            for (i, r) in Region::ALL.into_iter().enumerate() {
                let at = inside(&w, &ctx, w.rider_points(&ctx)[i], r.name());
                w.update(&[Act::Activate(at)], &ctx);
                let (want, _) = pages::row_of_slot(r.slot());
                assert_eq!(row(&w), Some(want), "{size}: {r:?}");
                w.update(&[Act::OpenTab(Tab::Clothes)], &ctx);
                settle(&mut w, &ctx);
            }
        }
    }
}
