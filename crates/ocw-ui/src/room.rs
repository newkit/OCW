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

use bevy::prelude::*;
use ocw_client::menu::model::{Action, Page, RideMode};
use ocw_client::menu::room::{Keeping, LoadStrip};
use ocw_render::RideView;
use ocw_world::Route;

use crate::menu::MenuState;
use crate::workshop::WorkshopState;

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
    /// Why the last ride did not start.
    pub failed: String,
    /// Whether the ride would be saved if it ended now (the app sets it
    /// while riding).
    pub keeping: Keeping,
    /// The end card's numbers.
    pub ended: Vec<String>,
    /// A line at the room's upper edge, and how long it stays (s).
    pub note: Option<(String, f64)>,
}

/// How long [`say`]'s line stays (s).
pub const NOTE_S: f64 = 10.0;

/// The room opens without its fly-in this time: the rider comes back from a
/// ride (spec 3.2.8: no camera flight).
#[derive(Resource)]
struct NoFlyIn;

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
        m.queue(Action::Close);
    }
    // A flight's captured pointer and state end with the ride.
    crate::god::free_pointer(world);
    if let Some(mut g) = world.get_resource_mut::<crate::god::GodStatus>() {
        *g = Default::default();
    }
}

/// Says `text` in the room for a while.
pub fn say(world: &mut World, text: impl Into<String>) {
    world.get_resource_or_init::<RoomPages>().note = Some((text.into(), NOTE_S));
}

/// A ride did not start: its page in the room says `why`.
pub fn failed(world: &mut World, why: impl Into<String>) {
    let mut pages = world.get_resource_or_init::<RoomPages>();
    pages.failed = why.into();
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
        Page::RideEnded => Some(pages.map(|p| p.ended.clone()).unwrap_or_default()),
        Page::NotStarted => Some(room::failed_text(pages.map_or("", |p| &p.failed))),
        _ => None,
    }
}

/// The strip follows the load: shown while one runs in the room, gone with
/// it (the head of the menu's input). The question of a world's unknown key
/// stays on top.
pub(crate) fn follow_load(world: &mut World) {
    let loading = in_room(world)
        && world
            .get_resource::<RoomPages>()
            .is_some_and(|p| p.loading.is_some());
    let ends = ends_in_room(world);
    let mut m = world.resource_mut::<MenuState>();
    m.menu.set_ends_in_room(ends);
    match (loading, m.menu.page()) {
        (true, Some(Page::LoadingRide | Page::ConfirmTrust)) => {}
        (true, _) => m.queue(Action::Show(Page::LoadingRide)),
        (false, Some(Page::LoadingRide)) => m.queue(Action::Hide(Page::LoadingRide)),
        (false, _) => {}
    }
}

/// The line of [`say`] in the room.
#[derive(Component)]
struct NoteText;

fn draw_note(
    mut commands: Commands,
    time: Option<Res<Time>>,
    at: Option<Res<Whereabouts>>,
    mut pages: ResMut<RoomPages>,
    mut line: Query<(Entity, &mut Text), With<NoteText>>,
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
        for (e, _) in &line {
            commands.entity(e).despawn();
        }
        return;
    };
    if let Ok((_, mut t)) = line.single_mut() {
        if t.0 != *text {
            t.0.clone_from(text);
        }
        return;
    }
    commands.spawn((
        Text::new(text.clone()),
        TextFont {
            font_size: bevy::text::FontSize::Vh(3.0),
            ..default()
        },
        TextColor(Color::WHITE),
        BackgroundColor(Color::srgba(0.04, 0.05, 0.07, 0.85)),
        Node {
            position_type: PositionType::Absolute,
            top: vh(12),
            align_self: AlignSelf::Center,
            justify_self: JustifySelf::Center,
            padding: UiRect::axes(vh(2), vh(1)),
            border_radius: BorderRadius::all(vh(1)),
            ..default()
        },
        GlobalZIndex(90),
        ocw_render::workshop::KeepInWorkshop,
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
        p.loading = None;
        p.note = None;
    }
    if let Some(mut v) = world.get_resource_mut::<RideView>() {
        v.no_ride = false;
    }
    crate::workshop::close_for_ride(world);
    true
}

/// Opens the room's scene, keeps it open and up to date with the rider
/// while the rider is in the room (the head of the workshop's systems).
pub(crate) fn keep_open(world: &mut World, mut seen: Local<Option<crate::workshop::RoomSeen>>) {
    if !in_room(world) {
        *seen = None;
        return;
    }
    let Some(mut s) = world.get_resource_mut::<WorkshopState>() else {
        return;
    };
    if !s.page_back {
        s.page_back = true;
    }
    let fly = world.remove_resource::<NoFlyIn>().is_none();
    crate::workshop::follow_room(world, &mut seen, fly);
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

    /// Back in the room nothing of a flight is left: no unicorn mode, the
    /// mouse pointer free.
    #[test]
    fn a_flight_ends_with_its_ride() {
        use crate::god::{FlightPointer, GodStatus};
        let mut app = App::new();
        app.insert_resource(GodStatus {
            active: true,
            flying: true,
            asking: false,
        })
        .insert_resource(FlightPointer { captured: true });
        back_to_room(app.world_mut());
        let w = app.world();
        assert_eq!(*w.resource::<GodStatus>(), GodStatus::default());
        assert!(!w.resource::<FlightPointer>().captured);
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
