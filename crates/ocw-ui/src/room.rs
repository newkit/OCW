//! The start room (spec 3.2.8): where the rider is – in the room, or in a
//! ride. One state ([`Whereabouts`]) for both apps, changed in two places
//! only: the app's start ([`start_in_room`], before its plugins) and the
//! start of a ride session ([`enter_ride`]).
//!
//! In the room there is **no ride**: no client, no server link, no world,
//! no recording and no ride sound. [`ocw_render::RideView`] stays (every
//! render system reads it) with a placeholder route, no riders and
//! [`ocw_render::RideView::no_ride`], so nothing of a ride is drawn. The
//! room itself is the workshop's scene: [`keep_open`] opens it and keeps
//! it open until a ride starts; its ‹ Back, *Go Ride!* and the small ride
//! window are off (there is nothing behind it).
//!
//! Ride systems run `.run_if(in_ride)`; console commands that need the
//! ride answer [`NOT_RIDING`].
//!
//! **There and back (stage 2):** [`RoomAccess`] says whether a ride of this
//! app may end in the room; [`RoomPages`] is what the app shows there and on
//! the way: the loading strip ([`RoomPages::loading`]), why a ride did not
//! start ([`failed`]), the end card ([`show_end_card`]) and a line in the
//! room ([`say`]). [`back_to_room`] is the way back; the app ends its own
//! ride (server, client, recording, world) before it.
//!
//! **The list (stage 3):** in the room the menu stands open at its list
//! ([`ocw_client::menu::room::RoomList`], filled here and by the app:
//! [`RoomPages::list`]) and the camera looks at the wall opposite the bikes
//! ([`follow_list`]) – at its board of open rooms while that page is open
//! ([`crate::open_rooms`]); the row *Workshop* gives the scene the room, Back from
//! there brings the list. A ride that starts while the trainer is still
//! connecting waits under its cover ([`RoomPages::waiting`]).

use bevy::prelude::*;
use ocw_client::menu::model::{Action, Page, RideMode};
use ocw_client::menu::room::{Keeping, LoadStrip, RoomList, TrainerNow, trainer_now};
use ocw_render::RideView;
use ocw_render::menu::ListRow;
use ocw_world::Route;

use crate::menu::MenuState;
use crate::start_cover::{CoverFor, RideReady, StartCover};
use crate::workshop::WorkshopState;
use crate::workshop::camera::View;

/// Where the rider is. Without the resource (the browser apps until stage
/// 12, headless tests): in a ride, as ever.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Whereabouts {
    /// In the start room: no ride.
    Room,
    /// In a ride.
    #[default]
    Ride,
}

/// Whether a ride of this app may end in the start room.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RoomAccess {
    /// No room: a kiosk, VR, the browser (until stage 12), and every start
    /// without the room (until stage 3 gives it its list). The menu's last
    /// row is *Quit*, nothing opens the room.
    #[default]
    Never,
    /// *End ride* leads there when the rider asks; nothing opens it by
    /// itself (a start that skipped the room for a given world or route).
    Asked,
    /// The rider was in the room: the end card comes at a route's end, and
    /// leaving a shared ride leads back.
    Home,
}

/// Whether the ride now can end in the room.
pub fn ends_in_room(world: &World) -> bool {
    !in_room(world)
        && world
            .get_resource::<RoomAccess>()
            .is_some_and(|a| *a != RoomAccess::Never)
}

/// Whether the ride now came out of the room ([`RoomAccess::Home`]).
pub fn from_room(world: &World) -> bool {
    !in_room(world) && world.get_resource::<RoomAccess>() == Some(&RoomAccess::Home)
}

/// What the app shows in the room and on the way there.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct RoomPages {
    /// The ride being loaded while the rider is in the room (the app sets
    /// it every frame).
    pub loading: Option<LoadStrip>,
    /// The ride left for, as its strip named it.
    pub place: String,
    /// Why the last ride did not start.
    pub failed: String,
    /// Whether the ride would be saved if it ended now (the app sets it
    /// while riding).
    pub keeping: Keeping,
    /// The end card's numbers.
    pub ended: Vec<String>,
    /// A line in the room, and how long it stays (s).
    pub note: Option<(String, f64)>,
    /// What the list shows (the app sets it; the trainer is the devices',
    /// here only what the app rides with else).
    pub list: RoomList,
    /// The trainer the ride waits for under its cover.
    pub waiting: Option<String>,
}

/// How long [`say`]'s line stays (s).
pub const NOTE_S: f64 = 10.0;

/// The room opens without its fly-in this time: the rider comes back from a
/// ride (spec 3.2.8: no camera flight).
#[derive(Resource)]
struct NoFlyIn;

/// How long the list takes no Enter, A or tap after the flight to it (s): one
/// meant to skip the flight must not start its first row.
const LIST_QUIET_S: f64 = 0.3;

/// Until when ([`crate::now`]) that is.
#[derive(Resource)]
struct ListQuiet(f64);

/// Whether the list just opened after the flight ([`LIST_QUIET_S`]).
pub(crate) fn list_just_opened(world: &World) -> bool {
    world
        .get_resource::<ListQuiet>()
        .is_some_and(|q| crate::now(world) < q.0)
}

/// What a command that needs a ride answers in the room.
pub const NOT_RIDING: &str = "not riding";

/// Run condition of the ride's systems: false in the start room.
pub fn in_ride(at: Option<Res<Whereabouts>>) -> bool {
    at.is_none_or(|w| *w == Whereabouts::Ride)
}

/// Whether the rider is in the start room.
pub fn in_room(world: &World) -> bool {
    world.get_resource::<Whereabouts>() == Some(&Whereabouts::Room)
}

/// Whether the room's list is what the rider sees.
pub(crate) fn list_open(world: &World) -> bool {
    in_room(world)
        && world
            .get_resource::<MenuState>()
            .is_some_and(|m| m.menu.page() == Some(ocw_client::menu::model::Page::Room))
}

/// The view of the room: a placeholder route, nobody on it, nothing of it
/// drawn.
pub fn room_view() -> RideView {
    RideView {
        no_ride: true,
        ..RideView::new(Route::test_loop())
    }
}

/// The app starts in the room (before its plugins are added, instead of
/// setting a ride up).
pub fn start_in_room(world: &mut World) {
    info!("start room: no ride, no world, no local server");
    world.insert_resource(Whereabouts::Room);
    world.insert_resource(room_view());
}

/// Back from a ride: the room, as after [`start_in_room`], without the
/// camera flight. The app has ended its ride before (saved it, dropped its
/// server, client and world) and rebuilds the scene after.
pub fn back_to_room(world: &mut World) {
    start_in_room(world);
    world.insert_resource(RoomAccess::Home);
    world.insert_resource(NoFlyIn);
    // A workshop open over the ride gives way to the room's own scene.
    if let Some(mut s) = world.get_resource_mut::<WorkshopState>() {
        s.scene = None;
        s.queued.clear();
    }
    // So does a page of the ride's menu (*End ride* while a console line
    // or a lost server ends it).
    if let Some(mut m) = world.get_resource_mut::<MenuState>() {
        m.menu.hide();
    }
    if let Some(mut p) = world.get_resource_mut::<RoomPages>() {
        p.waiting = None;
    }
    // A flight's state ends with the ride.
    crate::god::set_status(world, Default::default());
}

/// Says `text` in the room for a while.
pub fn say(world: &mut World, text: impl Into<String>) {
    world.get_resource_or_init::<RoomPages>().note = Some((text.into(), NOTE_S));
}

/// A ride did not start: its page in the room says `why`.
pub fn failed(world: &mut World, why: impl Into<String>) {
    // (Some reasons are a server's words.)
    let why: Vec<String> = (why.into().lines())
        .map(ocw_render::font::readable)
        .collect();
    let mut pages = world.get_resource_or_init::<RoomPages>();
    pages.failed = why.join("\n");
    // The strip goes with its load at once: one that failed within a frame
    // would open over this page and take it along.
    pages.loading = None;
    if let Some(mut m) = world.get_resource_mut::<MenuState>() {
        m.queue(Action::Show(Page::NotStarted));
    }
}

/// The end card with `numbers`.
pub fn show_end_card(world: &mut World, numbers: Vec<String>) {
    world.get_resource_or_init::<RoomPages>().ended = numbers;
    if let Some(mut m) = world.get_resource_mut::<MenuState>() {
        m.queue(Action::Show(Page::RideEnded));
    }
}

/// The pages' text (in the menu's view).
pub(crate) fn page_text(world: &World, page: Page) -> Option<Vec<String>> {
    use ocw_client::menu::room;
    let mode = world
        .get_resource::<crate::menu::MenuRideMode>()
        .map_or(RideMode::Alone, |m| m.0);
    let pages = world.get_resource::<RoomPages>();
    let keeping = pages.map(|p| p.keeping.clone()).unwrap_or_default();
    match page {
        Page::EndRide => Some(room::end_text(mode, &keeping)),
        Page::ConfirmEndHosted => Some(room::end_hosted_text(mode, &keeping)),
        // *Quit* where there is no room: a host is told the same.
        Page::ConfirmQuit => Some(room::disconnected(mode).into_iter().collect()),
        Page::JoinOpened => Some(crate::ride_line::question(world)),
        Page::RideEnded => Some(pages.map(|p| p.ended.clone()).unwrap_or_default()),
        Page::NotStarted => Some(room::failed_text(pages.map_or("", |p| &p.failed))),
        Page::NoTrainer => Some(room::no_trainer_text(&list_now(world))),
        Page::WaitTrainer => pages
            .and_then(|p| p.waiting.clone())
            .map(|n| vec![format!("Connecting to {n}. The ride waits for it.")]),
        _ => None,
    }
}

/// The strip follows the load: shown while one runs in the room, gone with
/// it (the head of the menu's input). The question of a world's unknown key
/// stays on top.
pub(crate) fn follow_load(world: &mut World) {
    let ends = ends_in_room(world);
    let loading = if in_room(world) {
        world
            .get_resource::<RoomPages>()
            .is_some_and(|p| p.loading.is_some())
    } else {
        ends && under_cover(world)
    };
    let list = in_room(world).then(|| list_now(world));
    // The ride that waits for its trainer goes on once it is there.
    let trainer = trainer(world);
    let waiting = world.get_resource_mut::<RoomPages>().and_then(|mut p| {
        if p.waiting.is_some() && !matches!(trainer, TrainerNow::Connecting(_)) {
            p.waiting = None;
        }
        p.waiting.clone()
    });
    let mut m = world.resource_mut::<MenuState>();
    m.menu.set_ends_in_room(ends);
    m.menu.set_room_list(list);
    match (waiting, m.menu.page()) {
        (Some(_), Some(Page::WaitTrainer)) | (None, None) => {}
        (Some(_), None) => m.queue(Action::Show(Page::WaitTrainer)),
        (None, Some(Page::WaitTrainer)) => m.queue(Action::Hide(Page::WaitTrainer)),
        _ => {}
    }
    match (loading, m.menu.page()) {
        (true, Some(Page::LoadingRide | Page::ConfirmTrust)) => {}
        (true, _) => m.queue(Action::Show(Page::LoadingRide)),
        (false, Some(Page::LoadingRide)) => m.queue(Action::Hide(Page::LoadingRide)),
        (false, _) => {}
    }
}

/// Out of the room, the strip goes on over the ride's cover until the ride
/// is in sight (spec 3.2.8 stage 10): what the ride waits for, and *Cancel*.
/// A trainer it waits for has its own page.
fn under_cover(world: &mut World) -> bool {
    let step = world
        .get_resource::<StartCover>()
        .filter(|c| c.cover == CoverFor::Ride && c.covered())
        .map(|c| c.waits_for(world.get_resource::<RideReady>().is_none_or(|r| r.0)));
    let Some(mut p) = world.get_resource_mut::<RoomPages>() else {
        return false;
    };
    let now = step.filter(|_| p.waiting.is_none()).map(|step| LoadStrip {
        place: p.place.clone(),
        step: step.into(),
        fraction: None,
    });
    let on = now.is_some();
    if p.loading != now {
        p.loading = now;
    }
    on
}

/// The rider's trainer now.
pub fn trainer(world: &World) -> TrainerNow {
    let base = world
        .get_resource::<RoomPages>()
        .map(|p| p.list.trainer.clone())
        .unwrap_or_default();
    match world.get_resource::<crate::menu::DevicesMenu>() {
        Some(d) => trainer_now(&d.0, base),
        None => base,
    }
}

/// What the list shows now.
fn list_now(world: &World) -> RoomList {
    let mut list = world
        .get_resource::<RoomPages>()
        .map(|p| p.list.clone())
        .unwrap_or_default();
    list.trainer = trainer(world);
    list.rooms = crate::open_rooms::summary(world);
    list.planned = crate::planned::summary(world);
    list
}

/// The rows of the list as drawn: picture, second line, mark.
pub(crate) fn list_rows(menu: &ocw_client::menu::model::Menu) -> Vec<ListRow> {
    use ocw_client::menu::room::RoomRow;
    let list = menu.room_list().cloned().unwrap_or_default();
    menu.room_rows()
        .into_iter()
        .map(|r| {
            r.map_or_else(ListRow::default, |r| ListRow {
                icon: Some(r.icon()),
                second: ocw_client::menu::room::second_lines(
                    &r.second(&list),
                    ocw_render::menu::LIST_SECOND_CHARS,
                ),
                mark: r == RoomRow::Connect,
                grey: false,
            })
        })
        .collect()
}

/// The list and the camera belong together (each frame in the room): the
/// list opens once the flight at the app's start is over, or when Back in
/// the workshop asks for it, and then the camera turns to its wall; a way
/// into the workshop hides the list. `was_home`: the camera's place in the
/// last frame.
fn follow_list(world: &mut World, was_home: &mut bool) {
    let cover = world
        .get_resource::<crate::start_cover::StartCover>()
        .is_some_and(|c| c.covered());
    let menu = world.get_resource::<MenuState>().map(|m| m.menu.page());
    // (The rider's own page over the workshop: it stays as it is.)
    let over = (world.get_resource::<MenuState>()).is_some_and(|m| m.menu.over_workshop());
    let now = crate::now(world);
    let mut show = false;
    let mut hide = false;
    let flew;
    {
        let mut s = world.resource_mut::<WorkshopState>();
        s.hold_flight = cover;
        let s = &mut *s;
        let Some(w) = s.scene.as_mut() else { return };
        let layout = ocw_assets::workshop::layout(w.bikes.len());
        let home = w.view().at_wall();
        let flying = w.cam.on_start_flight();
        flew = flying;
        match menu {
            // Without a menu (a headless test of the scene) nothing leads.
            None => {}
            Some(Some(_)) if over => s.to_list = false,
            Some(None) if s.to_list => show = !flying,
            Some(None) => {
                if home && !flying && w.page.is_none() {
                    w.open_tab(w.tab);
                }
            }
            Some(Some(page)) => {
                s.to_list = false;
                if flying {
                    // A page opened by a script: the flight is over.
                    w.cam.finish();
                } else if !home && *was_home && page == Page::Room {
                    hide = true;
                } else {
                    // The board of open rooms and the calendar large beside
                    // their pages; the question about the trainer over a
                    // card leaves the camera there.
                    let view = match page {
                        p if crate::open_rooms::is_page(Some(p)) => View::Rooms,
                        p if crate::planned::is_page(Some(p)) => View::Planned,
                        Page::NoTrainer if home => w.view(),
                        _ => View::Home,
                    };
                    w.go_to_wall(view, &layout);
                }
            }
        }
        *was_home = w.view().at_wall();
    }
    if flew {
        world.insert_resource(ListQuiet(now + LIST_QUIET_S));
    }
    if (show || hide)
        && let Some(mut m) = world.get_resource_mut::<MenuState>()
    {
        if show {
            m.queue(Action::Show(Page::Room));
        } else {
            m.menu.hide();
        }
    }
}

/// The line of [`say`] in the room, and its text.
#[derive(Component)]
struct NoteLine;
#[derive(Component)]
struct NoteText;

/// Where the room beside the list begins, and the line's place over the
/// loading strip (vh).
const NOTE_LEFT_VH: f32 = crate::workshop::camera::ROOM_LIST_VH;
const NOTE_BOTTOM_VH: f32 = 19.0;

fn draw_note(
    mut commands: Commands,
    time: Option<Res<Time>>,
    at: Option<Res<Whereabouts>>,
    mut pages: ResMut<RoomPages>,
    lines: Query<Entity, With<NoteLine>>,
    mut line: Query<&mut Text, With<NoteText>>,
) {
    let dt = time.map_or(0.0, |t| t.delta_secs_f64());
    let room = at.is_some_and(|w| *w == Whereabouts::Room);
    if let Some((_, left)) = &pages.note {
        let left = left - dt;
        if left <= 0.0 || !room {
            pages.note = None;
        } else if let Some(n) = pages.bypass_change_detection().note.as_mut() {
            n.1 = left;
        }
    }
    let Some((text, _)) = &pages.note else {
        for e in &lines {
            commands.entity(e).despawn();
        }
        return;
    };
    if let Ok(mut t) = line.single_mut() {
        if t.0 != *text {
            t.0.clone_from(text);
        }
        return;
    }
    commands
        .spawn((
            // Under the wall's sheets, beside the list: the logo, the sheets
            // and the loading strip stay free.
            Node {
                position_type: PositionType::Absolute,
                bottom: vh(NOTE_BOTTOM_VH),
                left: vh(NOTE_LEFT_VH),
                right: vh(2),
                justify_content: JustifyContent::Center,
                ..default()
            },
            GlobalZIndex(90),
            Pickable::IGNORE,
            ocw_render::workshop::KeepInWorkshop,
            NoteLine,
        ))
        .with_child((
            Text::new(text.clone()),
            TextFont {
                font_size: bevy::text::FontSize::Vh(3.0),
                ..default()
            },
            TextColor(Color::WHITE),
            BackgroundColor(Color::srgba(0.04, 0.05, 0.07, 0.85)),
            Node {
                padding: UiRect::axes(vh(2), vh(1)),
                border_radius: BorderRadius::all(vh(1)),
                ..default()
            },
            Pickable::IGNORE,
            NoteText,
        ));
}

/// Draws a pixel of interface into a small picture in the ride camera's
/// colour format, once, in the room's first frames.
///
/// The interface needs a render pipeline per colour format. The room's
/// camera draws in the window's, the ride's in HDR (its atmosphere asks for
/// it), and a pipeline is compiled when it is first drawn with, beside all
/// the ride's own: until then nothing of the interface is seen – the ride's
/// cover neither. With no shaders kept by the graphics driver the
/// unfinished ride stood there for 1.3 s (marge).
#[derive(Component)]
struct WarmInterface;

/// The frames it is drawn: the pipeline is asked for in the first ones and
/// compiled in the background.
const WARM_FRAMES: u32 = 10;

fn warm_interface(
    mut commands: Commands,
    images: Option<ResMut<Assets<Image>>>,
    mut frames: Local<u32>,
    there: Query<Entity, With<WarmInterface>>,
) {
    let Some(mut images) = images.filter(|_| *frames <= WARM_FRAMES) else {
        return;
    };
    *frames += 1;
    if *frames == 1 {
        let format = bevy::render::render_resource::TextureFormat::Rgba8UnormSrgb;
        let image = images.add(Image::new_target_texture(8, 8, format, None));
        let cam = commands
            .spawn((
                Camera2d,
                Camera {
                    order: -20,
                    ..default()
                },
                bevy::camera::Hdr,
                Msaa::Off,
                bevy::camera::RenderTarget::Image(image.into()),
                WarmInterface,
            ))
            .id();
        commands.spawn((
            Node {
                width: px(4),
                height: px(4),
                ..default()
            },
            BackgroundColor(Color::WHITE),
            UiTargetCamera(cam),
            WarmInterface,
        ));
    } else if *frames > WARM_FRAMES {
        for e in &there {
            commands.entity(e).despawn();
        }
    }
}

/// The room's pages and its line (part of the shared menu's plugin).
pub(crate) fn build(app: &mut App) {
    app.init_resource::<RoomPages>()
        .init_resource::<RoomAccess>()
        .add_systems(
            Update,
            (
                draw_note,
                warm_interface.run_if(|at: Option<Res<Whereabouts>>| {
                    at.is_some_and(|w| *w == Whereabouts::Room)
                }),
            ),
        );
}

/// A ride session starts: out of the room, if the rider is in it (`true`).
/// The room closes – the bike on its stand is the one ridden – and the view
/// may draw a ride again. The app calls it before it reads the rider for
/// the session's hello.
pub fn enter_ride(world: &mut World) -> bool {
    if !in_room(world) {
        return false;
    }
    info!("start room: left for a ride");
    world.insert_resource(Whereabouts::Ride);
    world.insert_resource(RoomAccess::Home);
    if let Some(mut p) = world.get_resource_mut::<RoomPages>() {
        p.place = p.loading.take().map(|l| l.place).unwrap_or_default();
        p.note = None;
    }
    // (The strip stays, over the ride's cover: [`under_cover`].)
    if let Some(mut m) = world.get_resource_mut::<MenuState>()
        && m.menu.page() != Some(Page::LoadingRide)
    {
        m.menu.hide();
    }
    // Its trainer is on the way: the ride waits for it under its cover.
    if let TrainerNow::Connecting(name) = trainer(world)
        && let Some(mut p) = world.get_resource_mut::<RoomPages>()
    {
        p.waiting = Some(name);
    }
    if let Some(mut v) = world.get_resource_mut::<RideView>() {
        v.no_ride = false;
    }
    crate::workshop::close_for_ride(world);
    true
}

/// Opens the room's scene, keeps it open and up to date with the rider
/// while the rider is in the room (the head of the workshop's systems).
pub(crate) fn keep_open(
    world: &mut World,
    mut seen: Local<Option<crate::workshop::RoomSeen>>,
    mut was_home: Local<bool>,
) {
    if !in_room(world) {
        *seen = None;
        *was_home = false;
        return;
    }
    let Some(mut s) = world.get_resource_mut::<WorkshopState>() else {
        return;
    };
    if !s.room {
        s.page_back = true;
        s.room = true;
    }
    let fly = world.remove_resource::<NoFlyIn>().is_none();
    crate::workshop::follow_room(world, &mut seen, fly);
    follow_list(world, &mut was_home);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Resource, Default)]
    struct Ran(u32);

    fn app() -> App {
        let mut app = App::new();
        app.init_resource::<Ran>()
            .add_systems(Update, (|mut r: ResMut<Ran>| r.0 += 1).run_if(in_ride));
        app
    }

    /// The interface is drawn once in the ride camera's colour format while
    /// the rider is in the room, and only there.
    #[test]
    fn the_room_warms_the_interface_for_the_rides_camera() {
        let mut app = App::new();
        app.insert_resource(Assets::<Image>::default());
        build(&mut app);
        let cams = |app: &mut App| {
            app.world_mut()
                .query_filtered::<(&bevy::camera::RenderTarget, Has<bevy::camera::Hdr>), With<Camera>>()
                .iter(app.world())
                .map(|(t, hdr)| hdr && matches!(t, bevy::camera::RenderTarget::Image(_)))
                .collect::<Vec<_>>()
        };
        app.update();
        assert!(cams(&mut app).is_empty(), "not in a ride");
        start_in_room(app.world_mut());
        app.update();
        assert_eq!(cams(&mut app), [true], "beside the screen, in HDR");
        let drawn = app
            .world_mut()
            .query::<(&Node, &UiTargetCamera)>()
            .iter(app.world())
            .count();
        assert_eq!(drawn, 1);
        for _ in 0..3 * WARM_FRAMES {
            app.update();
        }
        assert!(cams(&mut app).is_empty(), "gone, and not again");
        let left = app
            .world_mut()
            .query::<&WarmInterface>()
            .iter(app.world())
            .count();
        assert_eq!(left, 0);
    }

    /// Back in the room nothing of a flight is left: no unicorn mode, no
    /// orbit around the unicorn.
    #[test]
    fn a_flight_ends_with_its_ride() {
        use crate::god::GodStatus;
        use ocw_render::camera::FlightOrbit;
        let mut app = App::new();
        app.insert_resource(GodStatus {
            active: true,
            flying: true,
            asking: false,
        })
        .insert_resource(FlightOrbit(Some(Default::default())));
        back_to_room(app.world_mut());
        let w = app.world();
        assert_eq!(*w.resource::<GodStatus>(), GodStatus::default());
        assert_eq!(*w.resource::<FlightOrbit>(), FlightOrbit(None));
    }

    /// A ride that fails within a frame of its strip (a join refused on the
    /// same machine) shows its page, whether the strip was open or not.
    #[test]
    fn a_ride_that_fails_at_once_still_says_so() {
        for open in [false, true] {
            let mut app = App::new();
            app.init_resource::<MenuState>()
                .init_resource::<RoomPages>();
            start_in_room(app.world_mut());
            app.world_mut().resource_mut::<RoomPages>().loading = Some(LoadStrip {
                place: "Shared ride".into(),
                step: "connecting to the server".into(),
                fraction: None,
            });
            let frame = |app: &mut App| {
                follow_load(app.world_mut());
                let mut m = app.world_mut().resource_mut::<MenuState>();
                for a in m.take_queued() {
                    m.menu.apply(a);
                }
            };
            if open {
                frame(&mut app);
                let m = app.world().resource::<MenuState>();
                assert_eq!(m.menu.page(), Some(Page::LoadingRide));
            }
            failed(app.world_mut(), "refused");
            for _ in 0..3 {
                frame(&mut app);
                let m = app.world().resource::<MenuState>();
                assert_eq!(m.menu.page(), Some(Page::NotStarted), "open {open}");
            }
        }
    }

    /// [`say`]'s line stands for ten seconds and goes.
    #[test]
    fn the_rooms_line_goes_after_ten_seconds() {
        use bevy::time::TimeUpdateStrategy::ManualDuration;
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(ManualDuration(std::time::Duration::from_millis(100)));
        build(&mut app);
        start_in_room(app.world_mut());
        app.update();
        say(app.world_mut(), "Ride saved: 6.0 km in 10:00");
        let shown = |app: &mut App| {
            app.world_mut()
                .query_filtered::<&Text, With<NoteText>>()
                .iter(app.world())
                .map(|t| t.0.clone())
                .collect::<Vec<_>>()
        };
        for _ in 0..95 {
            app.update();
        }
        assert_eq!(shown(&mut app), ["Ride saved: 6.0 km in 10:00"]);
        for _ in 0..10 {
            app.update();
        }
        assert!(shown(&mut app).is_empty());
        assert_eq!(app.world().resource::<RoomPages>().note, None);
    }

    #[test]
    fn ride_systems_wait_in_the_room_and_run_without_the_state() {
        let mut app = app();
        app.update();
        assert_eq!(app.world().resource::<Ran>().0, 1, "no state: a ride");
        assert!(!enter_ride(app.world_mut()), "not in the room");
        start_in_room(app.world_mut());
        assert!(in_room(app.world()));
        assert!(app.world().resource::<RideView>().no_ride);
        app.update();
        assert_eq!(app.world().resource::<Ran>().0, 1);
        assert!(enter_ride(app.world_mut()));
        assert!(!app.world().resource::<RideView>().no_ride);
        app.update();
        assert_eq!(app.world().resource::<Ran>().0, 2);
        assert!(!enter_ride(app.world_mut()), "once");
    }
}
