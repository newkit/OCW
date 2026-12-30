//! The workshop in the app (spec §11.4, §14 Phase 4, 4J): the menu opens
//! it, every device reaches every screen, leaving applies the bike, the
//! console commands change the wallet. Headless: the stepped local
//! server, the virtual trainer, no window.

use std::time::Duration;

use bevy::input::touch::{TouchInput, TouchPhase};
use bevy::time::TimeUpdateStrategy;
use clap::Parser;
use ocw_render::console::ConsoleCorePlugin;
use ocw_world::Route;

use super::*;
use crate::connection::{ClientState, ConnectionPlugin};
use crate::menu::MenuPlugin;
use crate::settings::RiderProfiles;
use ocw_assets::parts::{Catalogue, Slot};
use ocw_core::{ProfileId, Rgb};
use ocw_render::RideView;
use ocw_render::console::{ConsoleState, Permission};
use ocw_render::menu::InputContext;
use ocw_render::workshop::{WorkshopPointer, WorkshopPointerEvent, WorkshopView};
use ocw_ui::workshop::input::Act;
use ocw_ui::workshop::model::Workshop;

/// A new local rider's hearts (1,000 ♥ since 2026-12-01).
const START: i64 = ocw_core::hearts::START_HEARTS as i64;

fn cat() -> &'static Catalogue {
    ocw_assets::shipped::catalogue()
}

/// The app with a rider saved before 2026-12-01 (no bike key: the road
/// bike), as most of these tests expect on the stand.
pub(crate) fn app() -> App {
    app_with(ocw_client::riders::Rider {
        bike: None,
        ..Default::default()
    })
}

/// The app with `riding` as the riding rider.
fn app_with(riding: ocw_client::riders::Rider) -> App {
    app_on(riding, None)
}

/// The same with its local wallet kept in `store` (else in memory).
fn app_on(
    riding: ocw_client::riders::Rider,
    store: Option<ocw_ui::workshop::wallet::WalletStore>,
) -> App {
    let capture = std::env::temp_dir().join(format!("ocw-workshop-test-{}", std::process::id()));
    let args = Args::parse_from([
        "ocw-desktop",
        "--bots",
        "0",
        "--virtual",
        "--capture",
        capture.to_str().unwrap(),
    ]);
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, ConsoleCorePlugin))
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
            20,
        )))
        .add_message::<AppExit>()
        .add_message::<TouchInput>()
        .init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<ButtonInput<MouseButton>>()
        .insert_resource(args)
        .insert_resource(RideView::new(Route::test_loop()))
        .insert_resource(crate::connection::Ghosts(None))
        .insert_resource(RiderProfiles {
            riders: Default::default(),
            path: None,
            riding,
        });
    if let Some(store) = store {
        app.insert_resource(store);
    }
    app.add_plugins((
        ConnectionPlugin {
            route: Route::test_loop(),
        },
        crate::devices::DevicesPlugin,
        crate::input::InputPlugin,
        MenuPlugin,
        WorkshopPlugin,
    ));
    app.world_mut().resource_mut::<ConsoleState>().permission = Permission::Dev;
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

fn frames(app: &mut App, n: usize) {
    for _ in 0..n {
        app.update();
    }
}

fn run(app: &mut App, line: &str) {
    app.world_mut().resource_mut::<ConsoleState>().queue(line);
    frames(app, 3);
}

fn view(app: &App) -> WorkshopView {
    app.world().resource::<WorkshopView>().clone()
}

fn scene(app: &App) -> Workshop {
    app.world()
        .resource::<WorkshopState>()
        .scene
        .clone()
        .expect("open")
}

fn balance(app: &App) -> i64 {
    app.world()
        .resource::<WorkshopState>()
        .wallet
        .balance("Rider")
}

/// Opens the menu and chooses Workshop (Resume, Ride, World, Workshop).
fn open_from_menu(app: &mut App) {
    tap(app, KeyCode::Escape);
    for _ in 0..3 {
        tap(app, KeyCode::ArrowDown);
    }
    tap(app, KeyCode::Enter);
    frames(app, 3);
}

/// A new rider (the user, 2026-12-01: "make the default bike for a new
/// rider the foldable bike. give him 1000 hearts as a start"): signed out,
/// the local wallet's 1,000 ♥ and the folding bike on the stand, ridden.
#[test]
fn a_new_rider_rides_the_folding_bike_with_1000_hearts() {
    let mut app = app_with(ocw_client::riders::Rider::default());
    open_from_menu(&mut app);
    let v = view(&app);
    assert_eq!(v.hearts, "1,000 ♥ · local test wallet");
    assert_eq!(v.bikes.len(), 7);
    {
        let s = app.world().resource::<WorkshopState>();
        let g = s.wallet.get("Rider").unwrap();
        assert_eq!(g.active_bike().profile(), ProfileId::Folding);
    }
    let c = &app.world().resource::<ClientState>().0;
    assert_eq!(c.profile().bike, ProfileId::Folding, "ridden");
}

#[test]
fn the_menu_opens_the_scene_and_leaving_returns_to_it() {
    let mut app = app();
    open_from_menu(&mut app);
    let v = view(&app);
    assert!(v.open, "the scene is open");
    assert_eq!(v.bikes.len(), 7, "the seven starter bikes");
    assert_eq!(
        v.hearts, "1,000 ♥ · local test wallet",
        "signed out: marked local"
    );
    assert!(!app.world().resource::<ocw_render::menu::MenuView>().open);
    assert_eq!(
        *app.world().resource::<InputContext>(),
        InputContext::Workshop
    );
    // The ride goes on under it in autodrive.
    let c = &app.world().resource::<ClientState>().0;
    assert!(c.autodrive() && c.steering_held());
    // Esc in the overview leaves to the menu's top page; the ride's
    // steering comes back.
    tap(&mut app, KeyCode::Escape);
    frames(&mut app, 3);
    assert!(!view(&app).open);
    let menu = app.world().resource::<ocw_render::menu::MenuView>().clone();
    assert!(menu.open && menu.title == "Open Cycling World", "{menu:?}");
}

#[test]
fn keyboard_cycles_swaps_and_leaving_applies_the_bike() {
    let mut app = app();
    run(&mut app, "workshop open");
    assert!(view(&app).open);
    // The arrows move the focus over the room's items (the user,
    // 2026-12-01): to the first hung bike; Enter flies to it on the wall,
    // Enter again puts it onto the stand.
    use KeyCode::{ArrowLeft as L, ArrowRight as R, ArrowUp as U};
    for k in [R, R, R, R, L, L, L, L, L, L, L, U, R, R, R, R] {
        if scene(&app).room_sel == Some(ocw_ui::workshop::model::RoomItem::Bike(1)) {
            break;
        }
        tap(&mut app, k);
    }
    assert_eq!(scene(&app).focus, 1);
    assert_eq!(view(&app).focus, Some(1));
    tap(&mut app, KeyCode::Enter);
    frames(&mut app, 50);
    assert_eq!(
        scene(&app).view(),
        camera::View::Wall(1),
        "flown to the wall"
    );
    tap(&mut app, KeyCode::Enter);
    assert!(view(&app).swap.is_some(), "the swap plays");
    frames(&mut app, 80);
    let s = scene(&app);
    assert_eq!(s.stand, 1);
    let id = s.bikes[1].clone();
    let st = app.world().resource::<WorkshopState>();
    assert_eq!(st.wallet.get("Rider").unwrap().active, id);
    // The server still rides the old bike: changes apply when leaving.
    let c = &app.world().resource::<ClientState>().0;
    assert_eq!(c.profile().bike, ProfileId::Road);
    tap(&mut app, KeyCode::Escape);
    frames(&mut app, 5);
    let c = &app.world().resource::<ClientState>().0;
    assert_eq!(c.profile().bike.id(), id, "applied on leaving");
}

#[test]
fn the_stand_hotspots_and_the_picker_with_the_keyboard() {
    let mut app = app();
    run(&mut app, "hearts.grant 1000");
    assert_eq!(balance(&app), START + 1000);
    run(&mut app, "workshop open");
    tap(&mut app, KeyCode::Enter);
    frames(&mut app, 40);
    let v = view(&app);
    assert_eq!(v.hotspots.len(), ocw_assets::bikes::HOTSPOT_SLOTS.len());
    assert_eq!(v.hotspots.iter().filter(|h| h.focused).count(), 1);
    // E / Q step through the slots.
    let before = scene(&app).hotspot;
    tap(&mut app, KeyCode::KeyE);
    assert_eq!(scene(&app).hotspot, before + 1);
    tap(&mut app, KeyCode::KeyQ);
    assert_eq!(scene(&app).hotspot, before);
    // Enter opens the picker of the focused slot.
    tap(&mut app, KeyCode::Enter);
    frames(&mut app, 45);
    let p = view(&app).picker.expect("picker");
    // A part slot's picker shows tiles: the fitted part first.
    assert!(p.tiles.is_some());
    assert!(p.rows[0].right.contains("equipped"), "{:?}", p.rows[0]);
    assert!(!p.detail.is_empty());
    tap(&mut app, KeyCode::Escape);
    assert!(view(&app).picker.is_none());
}

#[test]
fn console_commands_buy_sell_and_list() {
    let mut app = app();
    run(&mut app, "hearts.grant 500");
    run(&mut app, "workshop.buy tyres.road.performance --bike road");
    assert_eq!(balance(&app), START + 500 - 164);
    let st = app.world().resource::<WorkshopState>();
    let g = st.wallet.get("Rider").unwrap();
    let item = g.equipped("road", Slot::Tyres).expect("fitted").id;
    run(&mut app, &format!("workshop.sell {item}"));
    assert_eq!(
        balance(&app),
        START + 500,
        "full refund before the first ride"
    );
    // Not fitting, not affordable: refused, nothing booked.
    run(&mut app, "workshop.buy tyres.mtb.xc --bike road");
    run(&mut app, "workshop.buy frame.tt.top --bike tt");
    assert_eq!(balance(&app), START + 500);
    run(&mut app, "workshop.paint #43A047 --bike gravel");
    let st = app.world().resource::<WorkshopState>();
    let g = st.wallet.get("Rider").unwrap();
    assert_eq!(g.bike("gravel").unwrap().paint(), Some(Rgb(0x43A047)));
    // bikes.select outside the workshop applies at once.
    run(&mut app, "bikes.select mtb");
    let c = &app.world().resource::<ClientState>().0;
    assert_eq!(c.profile().bike, ProfileId::Mountain);
}

#[test]
fn virtual_power_earns_no_hearts() {
    let mut app = app();
    run(&mut app, "sim.power 900");
    frames(&mut app, 50 * 30);
    let c = &app.world().resource::<ClientState>().0;
    assert_eq!(c.server_hearts(), 0, "the virtual trainer earns nothing");
    assert_eq!(balance(&app), START);
}

fn touch(app: &mut App, phase: TouchPhase, id: u64, at: Vec2) {
    app.world_mut().write_message(TouchInput {
        phase,
        position: at,
        window: Entity::PLACEHOLDER,
        force: None,
        id,
    });
    app.update();
}

#[test]
fn touch_swipes_through_the_bikes_and_two_fingers_go_back() {
    let mut app = app();
    run(&mut app, "workshop open");
    // A fast swipe to the left: the next bike.
    let y = 400.0;
    touch(&mut app, TouchPhase::Started, 1, Vec2::new(900.0, y));
    touch(&mut app, TouchPhase::Moved, 1, Vec2::new(700.0, y));
    touch(&mut app, TouchPhase::Moved, 1, Vec2::new(500.0, y));
    touch(&mut app, TouchPhase::Ended, 1, Vec2::new(480.0, y));
    assert_eq!(scene(&app).focus, 1);
    assert!(view(&app).touch, "touch hints and the Back button");
    assert!(
        view(&app).hint.contains("Tap: go there"),
        "{}",
        view(&app).hint
    );
    // A two-finger tap: back (from the wall to the overview).
    touch(&mut app, TouchPhase::Started, 2, Vec2::new(300.0, y));
    touch(&mut app, TouchPhase::Started, 3, Vec2::new(400.0, y));
    touch(&mut app, TouchPhase::Ended, 2, Vec2::new(300.0, y));
    touch(&mut app, TouchPhase::Ended, 3, Vec2::new(400.0, y));
    assert_eq!(scene(&app).view(), camera::View::Overview);
    // The on-screen Back button leaves.
    app.world_mut()
        .resource_mut::<WorkshopPointer>()
        .0
        .push(WorkshopPointerEvent::Back);
    frames(&mut app, 3);
    assert!(!view(&app).open);
}

/// Spec 14 Phase 4, 4G *A row that swipes* (11.4.3 T4, through the app's
/// input): while a finger is on the picker's swiped tile row, its swipe is
/// the row's – the scene does not swipe through the bikes (nor turn the
/// rider); without the row the same swipe does.
#[test]
fn a_swipe_on_the_tile_row_is_not_the_scenes() {
    use ocw_render::workshop_strip::TileStripState;
    let mut app = app();
    run(&mut app, "workshop open");
    let swipe = |app: &mut App| {
        let y = 400.0;
        touch(app, TouchPhase::Started, 1, Vec2::new(900.0, y));
        touch(app, TouchPhase::Moved, 1, Vec2::new(700.0, y));
        touch(app, TouchPhase::Moved, 1, Vec2::new(500.0, y));
        touch(app, TouchPhase::Ended, 1, Vec2::new(480.0, y));
        frames(app, 30);
    };
    assert_eq!(scene(&app).focus, 0);
    app.insert_resource(TileStripState::owning());
    swipe(&mut app);
    assert_eq!(scene(&app).focus, 0, "the row's swipe");
    app.world_mut().remove_resource::<TileStripState>();
    swipe(&mut app);
    assert_eq!(scene(&app).focus, 1, "the scene's swipe");
}

#[test]
fn the_gamepad_reaches_every_screen() {
    use bevy::input::gamepad::{Gamepad, GamepadButton};
    let mut app = app();
    run(&mut app, "workshop open");
    let pad = app.world_mut().spawn(Gamepad::default()).id();
    let press = |app: &mut App, b: GamepadButton| {
        app.world_mut()
            .get_mut::<Gamepad>(pad)
            .unwrap()
            .digital_mut()
            .press(b);
        app.update();
        let mut g = app.world_mut().get_mut::<Gamepad>(pad).unwrap();
        g.digital_mut().release(b);
        g.digital_mut().clear();
        app.update();
    };
    use ocw_ui::workshop::model::RoomItem;
    // The focus starts on the stand bike; the D-pad moves it over the
    // room's items (the user, 2026-12-01), A flies there, B back.
    frames(&mut app, 2);
    assert_eq!(
        scene(&app).room_sel,
        Some(RoomItem::Bike(scene(&app).stand))
    );
    press(&mut app, GamepadButton::DPadRight);
    assert_ne!(
        scene(&app).room_sel,
        Some(RoomItem::Bike(scene(&app).stand)),
        "moved"
    );
    assert!(view(&app).hint.contains("Ⓐ"), "{}", view(&app).hint);
    choose(&mut app, RoomItem::Mirror);
    press(&mut app, GamepadButton::South);
    frames(&mut app, 50);
    assert_eq!(scene(&app).view(), camera::View::Mirror);
    press(&mut app, GamepadButton::East);
    frames(&mut app, 50);
    assert_eq!(scene(&app).view(), camera::View::Overview);
    // A: the stand; RB: next slot; A: the picker; Y pins; B, B, B leave.
    press(&mut app, GamepadButton::South);
    frames(&mut app, 40);
    assert_eq!(scene(&app).view(), camera::View::Stand);
    press(&mut app, GamepadButton::RightTrigger);
    assert_eq!(scene(&app).hotspot, 1);
    press(&mut app, GamepadButton::South);
    assert!(scene(&app).picker.is_some());
    press(&mut app, GamepadButton::North);
    assert!(scene(&app).picker.as_ref().unwrap().pinned.is_some());
    press(&mut app, GamepadButton::East);
    press(&mut app, GamepadButton::East);
    press(&mut app, GamepadButton::East);
    frames(&mut app, 3);
    assert!(!view(&app).open);
}

/// The room's focus on `item` (as the arrows would put it).
fn choose(app: &mut App, item: ocw_ui::workshop::model::RoomItem) {
    app.world_mut()
        .resource_mut::<WorkshopState>()
        .scene
        .as_mut()
        .expect("open")
        .room_sel = Some(item);
}

/// Into the character editor: the mirror chosen, Enter flies there,
/// Enter again dresses the rider.
fn to_mirror(app: &mut App) {
    run(app, "workshop open");
    choose(app, ocw_ui::workshop::model::RoomItem::Mirror);
    tap(app, KeyCode::Enter);
    frames(app, 50);
    assert_eq!(scene(app).view(), camera::View::Mirror);
    tap(app, KeyCode::Enter);
    frames(app, 40);
    assert_eq!(
        scene(app).view(),
        camera::View::Dress {
            front: false,
            face: false,
            part: None,
        }
    );
}

/// From the dressing room to the workshop (the user's iPhone, 2026-12-02:
/// "i cannot switch to the workshop from there, how should that work?",
/// "add a clickable arrow on the left side that says < workshop"): the
/// "‹ Workshop" at the left edge shows, the arrows reach it and Enter
/// flies to the room; its tap / click does the same; Esc goes back to the
/// room too. The body markers sit on the turned rider's bones.
#[test]
fn the_dressing_room_goes_back_to_the_workshop() {
    let mut app = app();
    to_mirror(&mut app);
    frames(&mut app, 5);
    assert_eq!(view(&app).to_workshop, Some(false), "‹ Workshop shown");
    assert!(
        view(&app).hint.contains("Esc: workshop"),
        "{}",
        view(&app).hint
    );
    // The arrows reach it (it is the leftmost item).
    for _ in 0..16 {
        if scene(&app).to_workshop_focus {
            break;
        }
        tap(&mut app, KeyCode::ArrowLeft);
    }
    assert!(scene(&app).to_workshop_focus, "the arrows reach ‹ Workshop");
    assert_eq!(view(&app).to_workshop, Some(true));
    assert!(view(&app).hotspots.iter().all(|h| !h.focused));
    tap(&mut app, KeyCode::Enter);
    frames(&mut app, 60);
    assert_eq!(scene(&app).view(), camera::View::Overview);
    assert_eq!(view(&app).to_workshop, None);
    // A tap or a click on it: the room as well.
    to_mirror(&mut app);
    app.world_mut()
        .resource_mut::<WorkshopPointer>()
        .0
        .push(WorkshopPointerEvent::ToWorkshop);
    frames(&mut app, 60);
    assert_eq!(scene(&app).view(), camera::View::Overview);
    assert!(view(&app).open, "still in the workshop");
    // Esc: the room (one step), not out of the workshop.
    to_mirror(&mut app);
    tap(&mut app, KeyCode::Escape);
    frames(&mut app, 60);
    assert_eq!(scene(&app).view(), camera::View::Overview);
    assert!(view(&app).open);
    // The markers follow the turned rider (the user's iPhone, 2026-12-02:
    // "when the torso is rotated, the blue dots stay in their place").
    to_mirror(&mut app);
    // (The gloves' button: on the hand.)
    let rest = view(&app).hotspots[9].pos;
    app.world_mut()
        .resource_mut::<WorkshopState>()
        .scene
        .as_mut()
        .expect("open")
        .dress
        .yaw = 2.0;
    frames(&mut app, 2);
    let v = view(&app);
    let t = app.world().resource::<Time>().elapsed_secs();
    let layout = ocw_assets::workshop::layout(scene(&app).bikes.len());
    let character = v.rider.as_ref().expect("the rider").look.character;
    let want = ocw_render::workshop::standing_rider_spots(&layout, &character, 2.0, t);
    for (h, w) in v.hotspots.iter().zip(want) {
        assert!(h.pos.distance(w) < 1e-3, "{} {} {}", h.label, h.pos, w);
    }
    assert!(
        v.hotspots[9].pos.distance(rest) > 0.05,
        "the hands' marker turned with the rider"
    );
}

/// From the bike stand to the dressing room (the user's iPhone,
/// 2026-12-02: "similar to the workshop switch arrow, make one for the
/// dressing room to go there from the bike stand"): "Dressing room ›" at
/// the right edge shows at the stand, the arrows reach it as the
/// rightmost item and Enter flies into the dressing room; its tap / click
/// does the same; not shown in the dressing room or over a picker.
#[test]
fn the_stand_goes_to_the_dressing_room() {
    let mut app = app();
    run(&mut app, "workshop open");
    frames(&mut app, 5);
    run(&mut app, "workshop station 3");
    frames(&mut app, 60);
    assert_eq!(scene(&app).view(), camera::View::Stand);
    assert_eq!(view(&app).to_dressing, Some(false), "Dressing room › shown");
    for _ in 0..16 {
        if scene(&app).to_dressing_focus {
            break;
        }
        tap(&mut app, KeyCode::ArrowRight);
    }
    assert!(scene(&app).to_dressing_focus, "the arrows reach it");
    assert_eq!(view(&app).to_dressing, Some(true), "its focus frame");
    assert!(view(&app).hotspots.iter().all(|h| !h.focused));
    tap(&mut app, KeyCode::Enter);
    frames(&mut app, 60);
    assert!(
        matches!(scene(&app).view(), camera::View::Dress { .. }),
        "{:?}",
        scene(&app).view()
    );
    assert_eq!(view(&app).to_dressing, None, "not in the dressing room");
    assert!(view(&app).to_workshop.is_some(), "‹ Workshop there instead");
    // A tap or a click on it from the stand: the dressing room as well.
    run(&mut app, "workshop station 3");
    frames(&mut app, 60);
    app.world_mut()
        .resource_mut::<WorkshopPointer>()
        .0
        .push(WorkshopPointerEvent::ToDressing);
    frames(&mut app, 60);
    assert!(matches!(scene(&app).view(), camera::View::Dress { .. }));
    assert!(view(&app).open, "still in the workshop");
    // Over the stand's picker it hides.
    run(&mut app, "workshop station 3");
    frames(&mut app, 60);
    tap(&mut app, KeyCode::Enter);
    frames(&mut app, 30);
    if scene(&app).picker.is_some() {
        assert_eq!(view(&app).to_dressing, None, "not over a picker");
    }
}

/// The garage door's "Go Ride! 🚴🏻" (the user, 2026-12-05: 'Add a new
/// button on the garage door "Go Ride! 🚴🏻"'; spec 4C *Go Ride*): opened
/// from the menu, its click, the arrows with Enter and the pad's D-pad
/// with A each leave the workshop into the ride – the menu stays closed,
/// the steering comes back.
#[test]
fn go_ride_leaves_the_workshop_into_the_ride() {
    use bevy::input::gamepad::{Gamepad, GamepadButton};
    let mut app = app();
    let riding = |app: &App| {
        assert!(!view(app).open, "the workshop closed");
        assert!(
            !app.world().resource::<ocw_render::menu::MenuView>().open,
            "no menu: the ride"
        );
        assert_eq!(*app.world().resource::<InputContext>(), InputContext::Ride);
        let c = &app.world().resource::<ClientState>().0;
        assert!(!c.steering_held(), "the steering is back");
    };
    // Its click (the button's pointer event).
    open_from_menu(&mut app);
    frames(&mut app, 60);
    assert_eq!(view(&app).go_ride, Some(false), "Go Ride! shown");
    app.world_mut()
        .resource_mut::<WorkshopPointer>()
        .0
        .push(WorkshopPointerEvent::GoRide);
    frames(&mut app, 5);
    riding(&app);
    // The keys: Up onto it (its focus frame), Enter.
    open_from_menu(&mut app);
    frames(&mut app, 60);
    for _ in 0..12 {
        if scene(&app).go_ride_focus {
            break;
        }
        tap(&mut app, KeyCode::ArrowUp);
    }
    assert!(scene(&app).go_ride_focus, "the arrows reach it");
    assert_eq!(view(&app).go_ride, Some(true), "its focus frame");
    tap(&mut app, KeyCode::Enter);
    frames(&mut app, 5);
    riding(&app);
    // The pad: D-pad Up onto it, A.
    open_from_menu(&mut app);
    frames(&mut app, 60);
    let pad = app.world_mut().spawn(Gamepad::default()).id();
    let press = |app: &mut App, b: GamepadButton| {
        app.world_mut()
            .get_mut::<Gamepad>(pad)
            .unwrap()
            .digital_mut()
            .press(b);
        app.update();
        let mut g = app.world_mut().get_mut::<Gamepad>(pad).unwrap();
        g.digital_mut().release(b);
        g.digital_mut().clear();
        app.update();
    };
    for _ in 0..12 {
        if scene(&app).go_ride_focus {
            break;
        }
        press(&mut app, GamepadButton::DPadUp);
    }
    assert!(scene(&app).go_ride_focus, "the D-pad reaches it");
    press(&mut app, GamepadButton::South);
    frames(&mut app, 5);
    riding(&app);
    // Not in the dressing room.
    run(&mut app, "workshop open");
    frames(&mut app, 30);
    run(&mut app, "workshop dressing");
    frames(&mut app, 60);
    assert_eq!(view(&app).go_ride, None, "not in the dressing room");
}

/// The dressing room with the keyboard (spec 4C, W4; the tabs, v7.96):
/// the rider's thirteen buttons (one per category), the tabs on the left (the Character tab and
/// the body's regions) with the torso's open first, E / Q through its
/// slots, Tab / Shift+Tab through the tabs (each opens its first slot),
/// the helmet picker (owned / shop / locked), buying and wearing the TT
/// helmet, the glasses and a mirror lens applied at once, *Try on the
/// bike* and back; leaving sends the look and the kit.
#[test]
fn the_character_corner_with_the_keyboard() {
    let mut app = app();
    to_mirror(&mut app);
    let v = view(&app);
    let rider = v.rider.clone().expect("the rider at the mirror");
    assert!(!rider.on_stand && rider.kit.is_empty(), "the base kit");
    assert!(v.mirror, "the reflection");
    assert_eq!(
        v.hotspots.len(),
        13,
        "a button for every category: helmet, cap, hair, glasses, face, moustache, beard, jersey, body, gloves, shorts, socks, shoes"
    );
    let tabs = v.tabs.clone().expect("the dressing room's tabs");
    assert_eq!(tabs.sections[0], "Character");
    assert_eq!(tabs.sections[tabs.section], "Torso");
    assert_eq!(tabs.slots[0], "Jersey & colour");
    assert!(tabs.slots.iter().any(|s| s == "Jersey designs"));
    assert_eq!(
        scene(&app).dress.slot(),
        picker::MirrorSlot::Kit(Slot::Jersey)
    );
    // E steps to the jersey designs, Q back to the jersey.
    tap(&mut app, KeyCode::KeyE);
    assert_eq!(scene(&app).dress.slot(), picker::MirrorSlot::Pattern);
    tap(&mut app, KeyCode::KeyQ);
    // Down / up in screen space between the hotspots.
    let torso = scene(&app).dress.hotspot;
    tap(&mut app, KeyCode::ArrowUp);
    assert_ne!(scene(&app).dress.hotspot, torso);
    tap(&mut app, KeyCode::ArrowDown);
    assert_eq!(scene(&app).dress.hotspot, torso);
    // Shift+Tab twice: the head's tab, its helmet picker open at once.
    // The TT helmet (500 ♥) is locked at 500 − 1 ♥.
    run(&mut app, &format!("hearts.grant {}", 499 - START));
    for _ in 0..2 {
        shift_tab(&mut app);
    }
    assert_eq!(
        scene(&app).dress.section(),
        picker::Section::Head,
        "{:?}",
        view(&app).tabs
    );
    frames(&mut app, 40);
    let p = view(&app).picker.expect("the helmet picker");
    assert!(p.title.starts_with("Helmet"), "{}", p.title);
    assert!(p.swatches.is_some(), "the helmet's colour row");
    assert_eq!(p.rows[0].group.as_deref(), Some("Equipped"));
    let tt = p
        .rows
        .iter()
        .position(|r| r.left.starts_with("Time-trial helmet"))
        .expect("the TT helmet in the shop");
    assert!(
        p.rows[tt].locked && p.rows[tt].right.contains("needs 1 ♥ more"),
        "{:?}",
        p.rows[tt]
    );
    run(&mut app, "hearts.grant 1");
    // Focus it (the picker's tiles: → one tile, spec §14 Phase 4, 4N):
    // the live preview wears it; the card shows its benefit.
    for _ in 0..tt {
        tap(&mut app, KeyCode::ArrowRight);
    }
    let v = view(&app);
    assert_eq!(v.rider.as_ref().unwrap().kit, vec!["helmet-tt".to_string()]);
    let d = v.picker.unwrap().detail;
    assert!(
        d.iter()
            .any(|l| l.contains("W @25") && l.contains("pays off above")),
        "{d:?}"
    );
    // Buy: the dialog with Cancel focused; Up + Enter buys.
    tap(&mut app, KeyCode::Enter);
    tap(&mut app, KeyCode::ArrowUp);
    tap(&mut app, KeyCode::Enter);
    frames(&mut app, 3);
    assert_eq!(balance(&app), 0);
    let st = app.world().resource::<WorkshopState>();
    let g = st.wallet.get("Rider").unwrap();
    assert_eq!(g.kit_on(cat(), Slot::Helmet).unwrap().id, "helmet.tt.top");
    // Tab in the picker: the face's tab, the glasses (free).
    tap(&mut app, KeyCode::Tab);
    let p = view(&app).picker.unwrap();
    assert!(p.title.starts_with("Glasses"), "{}", p.title);
    assert_eq!(p.rows[0].right, "free");
    // A free choice applies at once: round glasses (the next tile).
    tap(&mut app, KeyCode::ArrowRight);
    tap(&mut app, KeyCode::Enter);
    frames(&mut app, 3);
    let riding = &app.world().resource::<RiderProfiles>().riding;
    assert_eq!(riding.character().glasses, 2);
    // ↑ to the lenses, → to the blue mirror lens, Enter: sunglasses.
    tap(&mut app, KeyCode::ArrowUp);
    for _ in 0..6 {
        tap(&mut app, KeyCode::ArrowRight);
    }
    let shown = view(&app).rider.unwrap().look.character.lens;
    assert_eq!(
        shown,
        ocw_core::character::lens_parse("mirror-blue"),
        "live"
    );
    tap(&mut app, KeyCode::Enter);
    frames(&mut app, 3);
    let riding = &app.world().resource::<RiderProfiles>().riding;
    assert_eq!(riding.lens.as_deref(), Some("mirror-blue"), "kept");
    // Back, then *Try on the bike* (the last tab).
    tap(&mut app, KeyCode::Escape);
    while scene(&app).dress.slot() != picker::MirrorSlot::TryOn {
        tap(&mut app, KeyCode::KeyE);
    }
    tap(&mut app, KeyCode::Enter);
    frames(&mut app, 40);
    assert_eq!(scene(&app).view(), camera::View::TryOn);
    assert!(view(&app).rider.unwrap().on_stand);
    tap(&mut app, KeyCode::Escape);
    frames(&mut app, 40);
    assert!(!view(&app).rider.unwrap().on_stand, "Back: standing again");
    // Leaving applies: the server rides with the TT helmet (Open, free
    // ride) and has the character with the lens.
    for _ in 0..3 {
        tap(&mut app, KeyCode::Escape);
    }
    frames(&mut app, 10);
    assert!(!view(&app).open);
    let c = &app.world().resource::<ClientState>().0;
    let me = c.rider_id().unwrap();
    assert!(c.rider_parts(me).contains(&"helmet.tt.top".to_string()));
    let effect = c.effective_profile();
    assert!(
        effect.cda_m2 < ProfileId::Road.profile().cda_m2,
        "the TT helmet counts in Open"
    );
}

/// The red fedora in the dressing room (spec 4C *Free kit items*): the
/// head's helmet picker offers it free and unlocked at 0 ♥, focusing it
/// puts it on the rider in the mirror, Wear takes it without a heart and
/// keeps it in the wallet; leaving sends it with the kit – the server
/// rides with it, the other riders' view draws it, and the physics stays
/// the plain helmet's.
#[test]
fn the_red_fedora_is_picked_free_and_worn() {
    let mut app = app();
    let before = {
        let c = &app.world().resource::<ClientState>().0;
        format!("{:?}", c.effective_profile())
    };
    run(&mut app, &format!("hearts.grant {}", -START));
    assert_eq!(balance(&app), 0);
    to_mirror(&mut app);
    for _ in 0..2 {
        shift_tab(&mut app);
    }
    frames(&mut app, 40);
    let p = view(&app).picker.expect("the helmet picker");
    assert!(p.title.starts_with("Helmet"), "{}", p.title);
    let k = p
        .rows
        .iter()
        .position(|r| r.left.starts_with("Red fedora"))
        .expect("the red fedora in the helmet picker");
    assert!(
        !p.rows[k].locked && p.rows[k].right == "free",
        "{:?}",
        p.rows[k]
    );
    for _ in 0..k {
        tap(&mut app, KeyCode::ArrowRight);
    }
    let v = view(&app);
    assert_eq!(
        v.rider.as_ref().unwrap().kit,
        vec!["helmet-red-fedora".to_string()],
        "the live preview"
    );
    // Wear: the dialog with Cancel focused; Up + Enter takes it.
    tap(&mut app, KeyCode::Enter);
    tap(&mut app, KeyCode::ArrowUp);
    tap(&mut app, KeyCode::Enter);
    frames(&mut app, 3);
    assert_eq!(balance(&app), 0, "free");
    {
        let st = app.world().resource::<WorkshopState>();
        let g = st.wallet.get("Rider").unwrap();
        assert_eq!(
            g.kit_on(cat(), Slot::Helmet).unwrap().id,
            "helmet.red-fedora.entry"
        );
    }
    assert_eq!(
        view(&app).rider.unwrap().kit,
        vec!["helmet-red-fedora".to_string()],
        "worn"
    );
    for _ in 0..4 {
        tap(&mut app, KeyCode::Escape);
    }
    frames(&mut app, 10);
    assert!(!view(&app).open);
    let c = &app.world().resource::<ClientState>().0;
    let me = c.rider_id().unwrap();
    let parts = c.rider_parts(me);
    assert!(parts.contains(&"helmet.red-fedora.entry".to_string()));
    assert_eq!(
        ocw_render::riders::kit_variants(parts),
        vec!["helmet-red-fedora".to_string()]
    );
    assert_eq!(
        format!("{:?}", c.effective_profile()),
        before,
        "a look only"
    );
}

/// The cycling glasses in the dressing room (spec 4C *Cycling glasses*):
/// the glasses' picker goes on after the three free ones with the pairs
/// that cost hearts – locked below their price, on the rider in the mirror
/// when focused, bought with the dialog, worn and kept in the wallet; the
/// frame takes its colour; the server and the other riders get the pair,
/// older apps the free glasses closest to it; choosing free glasses takes
/// the pair off again without losing it.
#[test]
fn the_cycling_glasses_are_bought_and_worn() {
    use ocw_core::glasses::PAIRS;
    let mut app = app();
    let price = i64::from(cat().get("glasses.shield-full.top").unwrap().hearts);
    run(&mut app, &format!("hearts.grant {}", price - 1 - START));
    to_mirror(&mut app);
    shift_tab(&mut app);
    frames(&mut app, 40);
    let glasses = |app: &App| view(app).picker.expect("the glasses' picker");
    while !view(&app)
        .picker
        .is_some_and(|p| p.title.starts_with("Glasses"))
    {
        tap(&mut app, KeyCode::Tab);
        frames(&mut app, 5);
    }
    let p = glasses(&app);
    assert_eq!(p.rows.len(), 3 + PAIRS.len());
    let k = p
        .rows
        .iter()
        .position(|r| r.left.starts_with(PAIRS[6].name))
        .expect("the full-frame shield");
    assert!(
        p.rows[k].locked && p.rows[k].right.contains("needs 1 ♥ more"),
        "{:?}",
        p.rows[k]
    );
    run(&mut app, "hearts.grant 1");
    for _ in p.focus..k {
        tap(&mut app, KeyCode::ArrowRight);
    }
    let v = view(&app);
    assert_eq!(
        v.rider.as_ref().unwrap().kit,
        vec![PAIRS[6].model, "helmet-off"],
        "on the bare head"
    );
    assert!(
        v.picker
            .unwrap()
            .detail
            .iter()
            .any(|l| l.contains("Looks only"))
    );
    tap(&mut app, KeyCode::Enter);
    tap(&mut app, KeyCode::ArrowUp);
    tap(&mut app, KeyCode::Enter);
    frames(&mut app, 3);
    assert_eq!(balance(&app), 0, "paid");
    let p = glasses(&app);
    assert!(p.rows[k].chosen && !p.rows[1].chosen, "worn");
    run(&mut app, "character --glasses-frame #D8402A");
    for _ in 0..4 {
        tap(&mut app, KeyCode::Escape);
    }
    frames(&mut app, 10);
    assert!(!view(&app).open);
    let c = &app.world().resource::<ClientState>().0;
    let me = c.rider_id().unwrap();
    assert_eq!(
        ocw_render::riders::kit_variants(c.rider_parts(me)),
        vec![PAIRS[6].model]
    );
    // Free glasses again: the pair comes off and stays owned.
    run(&mut app, "character --glasses 2");
    frames(&mut app, 10);
    let c = &app.world().resource::<ClientState>().0;
    assert!(c.rider_parts(me).is_empty(), "{:?}", c.rider_parts(me));
    let g = app.world().resource::<WorkshopState>();
    let g = g.wallet.get("Rider").unwrap();
    assert!(!g.kit.contains_key("glasses"));
    assert!(g.items.iter().any(|i| i.part == "glasses.shield-full.top"));
    let riding = &app.world().resource::<RiderProfiles>().riding;
    assert_eq!(riding.character().glasses, 1);
    assert_eq!(
        riding.character().glasses_frame,
        Some(ocw_core::Rgb(0xD8402A))
    );
}

/// The Christmas hat (spec 4C *Free kit items*): taken with the console
/// line the picker's Wear sends, free, worn; the server rides with it and
/// the other riders' view draws it.
#[test]
fn the_christmas_hat_is_taken_free_and_worn() {
    let mut app = app();
    run(&mut app, "workshop.buy helmet.christmas-hat.entry");
    assert_eq!(balance(&app), START, "free");
    {
        let st = app.world().resource::<WorkshopState>();
        let g = st.wallet.get("Rider").unwrap();
        assert_eq!(
            g.kit_on(cat(), Slot::Helmet).unwrap().id,
            "helmet.christmas-hat.entry"
        );
    }
    frames(&mut app, 10);
    let c = &app.world().resource::<ClientState>().0;
    let me = c.rider_id().unwrap();
    let parts = c.rider_parts(me);
    assert_eq!(
        ocw_render::riders::kit_variants(parts),
        vec!["helmet-christmas-hat".to_string()]
    );
}

/// Shift+Tab: the previous tab of the dressing room.
fn shift_tab(app: &mut App) {
    let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
    keys.press(KeyCode::ShiftLeft);
    keys.press(KeyCode::Tab);
    app.update();
    let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
    keys.release(KeyCode::Tab);
    keys.release(KeyCode::ShiftLeft);
    keys.clear();
    app.update();
}

/// The same dressing room with the gamepad (LB / RB the slots, LT / RT
/// the tabs, A, B), the mouse (hover and click on the rider's body, also
/// while a picker is open; the tabs) and touch (a tap on the body and on
/// a tab): the torso opens the jerseys, the feet the socks with their
/// colour, the face the glasses with their lenses, the Character tab the
/// whole editor (spec 4C *Dressing room*, v7.96).
#[test]
fn the_character_corner_with_gamepad_mouse_and_touch() {
    use bevy::input::gamepad::{Gamepad, GamepadButton};
    let mut app = app();
    to_mirror(&mut app);
    let pad = app.world_mut().spawn(Gamepad::default()).id();
    let press = |app: &mut App, b: GamepadButton| {
        app.world_mut()
            .get_mut::<Gamepad>(pad)
            .unwrap()
            .digital_mut()
            .press(b);
        app.update();
        let mut g = app.world_mut().get_mut::<Gamepad>(pad).unwrap();
        g.digital_mut().release(b);
        g.digital_mut().clear();
        app.update();
    };
    press(&mut app, GamepadButton::RightTrigger);
    assert_eq!(scene(&app).dress.slot(), picker::MirrorSlot::Pattern);
    press(&mut app, GamepadButton::LeftTrigger);
    assert_eq!(
        scene(&app).dress.slot(),
        picker::MirrorSlot::Kit(Slot::Jersey)
    );
    // RT: the next tab (the hands), its gloves open; B closes.
    press(&mut app, GamepadButton::RightTrigger2);
    assert_eq!(scene(&app).dress.section(), picker::Section::Hands);
    frames(&mut app, 40);
    assert!(view(&app).picker.unwrap().title.starts_with("Gloves"));
    press(&mut app, GamepadButton::East);
    assert!(scene(&app).picker.is_none());
    // RB on to *Try on the bike* (past the legs and the feet), A.
    for _ in 0..8 {
        if scene(&app).dress.slot() == picker::MirrorSlot::TryOn {
            break;
        }
        press(&mut app, GamepadButton::RightTrigger);
    }
    assert_eq!(scene(&app).dress.slot(), picker::MirrorSlot::TryOn);
    press(&mut app, GamepadButton::South);
    frames(&mut app, 40);
    assert_eq!(scene(&app).view(), camera::View::TryOn);
    assert!(view(&app).hint.contains("Ⓑ"), "{}", view(&app).hint);
    press(&mut app, GamepadButton::East);
    frames(&mut app, 40);
    assert_eq!(
        scene(&app).view(),
        camera::View::Dress {
            front: false,
            face: false,
            part: None,
        }
    );
    // The hotspots' screen positions (the 1280 × 720 default window).
    let points = |app: &App| {
        let st = app.world().resource::<WorkshopState>();
        let s = st.scene.as_ref().unwrap();
        let layout = ocw_assets::workshop::layout(s.bikes.len());
        let pose = s.pose(&layout);
        layout
            .rider_hotspots(1.0)
            .map(|p| pose.to_screen(Vec2::new(1280.0, 720.0), p))
    };
    // Touch: a tap on the socks' button opens the socks with their colour
    // row.
    let feet = points(&app)[11].expect("the socks in view");
    touch(&mut app, TouchPhase::Started, 7, feet);
    touch(&mut app, TouchPhase::Ended, 7, feet);
    frames(&mut app, 2);
    assert_eq!(
        scene(&app).dress.slot(),
        picker::MirrorSlot::Kit(Slot::Socks)
    );
    let p = view(&app).picker.expect("the socks picker");
    assert!(p.title.starts_with("Socks"), "{}", p.title);
    let row = p.swatches.expect("the socks' colour row");
    assert!(row.label.contains("socks"), "{}", row.label);
    // A tap on a swatch applies the socks' colour (kept in the rider).
    app.world_mut()
        .resource_mut::<WorkshopPointer>()
        .0
        .push(WorkshopPointerEvent::SwatchClick(4));
    frames(&mut app, 3);
    let socks = app
        .world()
        .resource::<RiderProfiles>()
        .riding
        .look()
        .design
        .socks;
    assert_eq!(socks, Some(ocw_core::bike::PALETTE[3]));
    // The mouse: a click near the jersey's button while the socks are open – the
    // jerseys with their colour row.
    frames(&mut app, 40);
    let torso = points(&app)[7].expect("the jersey in view");
    app.world_mut()
        .resource_mut::<WorkshopState>()
        .queued
        .push(Act::Activate(torso + Vec2::new(4.0, 6.0)));
    frames(&mut app, 2);
    assert_eq!(
        scene(&app).dress.slot(),
        picker::MirrorSlot::Kit(Slot::Jersey)
    );
    let p = view(&app).picker.expect("the jerseys");
    assert!(p.swatches.is_some(), "the jersey's colour row");
    // The tabs by touch or click: the torso's jersey designs, the newk.it
    // kit applied (with the rider's name on it, its colours).
    app.world_mut()
        .resource_mut::<WorkshopPointer>()
        .0
        .push(WorkshopPointerEvent::Tab(1));
    frames(&mut app, 45);
    let p = view(&app).picker.expect("the jersey designs");
    let newkit = p
        .rows
        .iter()
        .position(|r| r.left.contains("newk.it"))
        .expect("the newk.it kit");
    app.world_mut()
        .resource_mut::<WorkshopPointer>()
        .0
        .push(WorkshopPointerEvent::RowClick(newkit));
    frames(&mut app, 3);
    let look = app.world().resource::<RiderProfiles>().riding.look();
    assert_eq!(look.pattern, ocw_core::KitPattern::Newkit);
    // The Character tab: the whole editor, its eye colours too.
    app.world_mut()
        .resource_mut::<WorkshopPointer>()
        .0
        .push(WorkshopPointerEvent::Section(0));
    frames(&mut app, 2);
    let tabs = view(&app).tabs.unwrap();
    assert_eq!(tabs.sections[tabs.section], "Character");
    let eyes = tabs.slots.iter().position(|s| s == "Eye colour").unwrap();
    app.world_mut()
        .resource_mut::<WorkshopPointer>()
        .0
        .push(WorkshopPointerEvent::Tab(eyes));
    frames(&mut app, 45);
    assert!(view(&app).picker.unwrap().title.starts_with("Eye colour"));
}

/// Spec 4R, P1 (the user, 2026-12-13): a bike or body choice is only
/// chosen by a press. The beard tiles of the Character tab, through the
/// real input: the keyboard's arrows, the pointer's hover and its leaving,
/// the gamepad's pad and A, the mouse click – a focus or a hover shows the
/// preview on the rider (marked, with the hint) and saves nothing, leaving
/// the tile puts the saved beard back, Enter / A / a click choose it.
#[test]
fn a_beard_is_chosen_only_by_a_press_with_every_device() {
    use bevy::input::gamepad::{Gamepad, GamepadButton};
    let mut app = app();
    to_mirror(&mut app);
    let pad = app.world_mut().spawn(Gamepad::default()).id();
    let press = |app: &mut App, b: GamepadButton| {
        app.world_mut()
            .get_mut::<Gamepad>(pad)
            .unwrap()
            .digital_mut()
            .press(b);
        app.update();
        let mut g = app.world_mut().get_mut::<Gamepad>(pad).unwrap();
        g.digital_mut().release(b);
        g.digital_mut().clear();
        app.update();
    };
    // The Character tab, its beard.
    app.world_mut()
        .resource_mut::<WorkshopPointer>()
        .0
        .push(WorkshopPointerEvent::Section(0));
    frames(&mut app, 2);
    let tabs = view(&app).tabs.unwrap();
    let beard = tabs.slots.iter().position(|s| s == "Beard").unwrap();
    app.world_mut()
        .resource_mut::<WorkshopPointer>()
        .0
        .push(WorkshopPointerEvent::Tab(beard));
    frames(&mut app, 45);
    let beard_now = |app: &App| {
        app.world()
            .resource::<RiderProfiles>()
            .riding
            .character()
            .beard
    };
    let shown = |app: &App| view(app).rider.expect("the rider").look.character.beard;
    let p = view(&app).picker.expect("the beard tiles");
    assert!(p.title.starts_with("Beard"), "{}", p.title);
    let saved = beard_now(&app);
    let home = p.focus;
    assert!(
        p.rows[home].chosen && !p.rows[home].previewed,
        "✓ on the saved"
    );
    assert_eq!(p.subtitle, None, "no hint before a preview");
    // Keyboard: → previews the next beard on the rider, saves nothing.
    tap(&mut app, KeyCode::ArrowRight);
    let p = view(&app).picker.unwrap();
    assert_ne!(p.focus, home);
    assert!(p.rows[p.focus].previewed && !p.rows[p.focus].chosen);
    assert!(p.rows[home].chosen, "the saved one keeps its ✓");
    assert_eq!(p.subtitle.as_deref(), Some(ocw_ui::workshop::CHOOSE_HINT));
    assert_eq!(shown(&app) as usize, p.focus, "the rider shows the preview");
    assert_eq!(beard_now(&app), saved, "nothing saved by a focus");
    // The pointer: over another tile, then away – the saved one is back.
    let other = (home + 3) % p.rows.len();
    app.world_mut()
        .resource_mut::<WorkshopPointer>()
        .0
        .push(WorkshopPointerEvent::Row(other));
    frames(&mut app, 2);
    assert_eq!(shown(&app) as usize, other, "hover previews");
    assert_eq!(beard_now(&app), saved, "nothing saved by a hover");
    app.world_mut()
        .resource_mut::<WorkshopPointer>()
        .0
        .push(WorkshopPointerEvent::RowLeave);
    frames(&mut app, 3);
    assert_eq!(
        shown(&app) as usize,
        other,
        "not yet: the gap between tiles"
    );
    frames(&mut app, 12);
    let p = view(&app).picker.unwrap();
    assert_eq!(p.focus, home, "leaving puts the saved choice back");
    assert_eq!(shown(&app), saved);
    assert_eq!(beard_now(&app), saved);
    assert_eq!(p.subtitle, None);
    // A click chooses.
    app.world_mut().resource_mut::<WorkshopPointer>().0.extend([
        WorkshopPointerEvent::Row(other),
        WorkshopPointerEvent::RowClick(other),
    ]);
    frames(&mut app, 3);
    assert_eq!(beard_now(&app) as usize, other, "the click chose it");
    let p = view(&app).picker.unwrap();
    assert!(p.rows[other].chosen, "✓ moves to it once saved");
    // The gamepad: the pad's right previews, A chooses.
    press(&mut app, GamepadButton::DPadRight);
    let next = view(&app).picker.unwrap().focus;
    assert_ne!(next, other);
    assert_eq!(beard_now(&app) as usize, other, "the pad only previews");
    assert_eq!(shown(&app) as usize, next);
    press(&mut app, GamepadButton::South);
    frames(&mut app, 3);
    assert_eq!(beard_now(&app) as usize, next, "A chose it");
    // The keyboard: → and Enter.
    tap(&mut app, KeyCode::ArrowRight);
    let after = view(&app).picker.unwrap().focus;
    assert_eq!(beard_now(&app) as usize, next);
    tap(&mut app, KeyCode::Enter);
    frames(&mut app, 3);
    assert_eq!(beard_now(&app) as usize, after, "Enter chose it");
    // Back with a preview: the saved beard shows again.
    tap(&mut app, KeyCode::ArrowRight);
    assert_ne!(shown(&app) as usize, after);
    tap(&mut app, KeyCode::Escape);
    frames(&mut app, 3);
    assert_eq!(shown(&app) as usize, after, "Back restores");
    assert_eq!(beard_now(&app) as usize, after);
}

/// Spec 4R, P1: the jersey designer in the app – a click on a row selects
/// it and no longer steps its value, → previews (marked), Enter chooses.
#[test]
fn the_jersey_designer_needs_a_press_in_the_app() {
    let mut app = app();
    to_mirror(&mut app);
    // The torso's tab: the second slot is the jersey designs; the
    // designer's own page is the "Jersey designer" slot of the tab.
    let tabs = view(&app).tabs.unwrap();
    let designer = tabs
        .slots
        .iter()
        .position(|s| s.contains("designer"))
        .expect("the torso's jersey designer");
    app.world_mut()
        .resource_mut::<WorkshopPointer>()
        .0
        .push(WorkshopPointerEvent::Tab(designer));
    frames(&mut app, 45);
    let p = view(&app).picker.expect("the designer");
    let number_of = |app: &App| {
        app.world()
            .resource::<RiderProfiles>()
            .riding
            .look()
            .design
            .number
    };
    let number = p
        .rows
        .iter()
        .position(|r| r.left == "Race number")
        .expect("the race number field");
    let saved = number_of(&app);
    // A click selects the row, its value stays.
    app.world_mut()
        .resource_mut::<WorkshopPointer>()
        .0
        .push(WorkshopPointerEvent::RowClick(number));
    frames(&mut app, 3);
    let p = view(&app).picker.unwrap();
    assert_eq!(p.focus, number);
    assert!(!p.rows[number].previewed, "a click does not step");
    // → previews the next number, marked; nothing saved.
    tap(&mut app, KeyCode::ArrowRight);
    let p = view(&app).picker.unwrap();
    assert!(p.rows[number].previewed, "{:?}", p.rows[number]);
    assert!(p.rows[number].right.contains("preview"));
    assert_eq!(number_of(&app), saved);
    // Enter chooses it.
    tap(&mut app, KeyCode::Enter);
    frames(&mut app, 3);
    assert_eq!(number_of(&app), saved + 1, "Enter applied the design");
}

/// What the panel's observers push (a click, a tap), as they do.
fn point(app: &mut App, events: &[WorkshopPointerEvent]) {
    app.world_mut()
        .resource_mut::<WorkshopPointer>()
        .0
        .extend_from_slice(events);
    frames(app, 3);
}

/// The jersey designer opened; the race number's row.
fn open_designer(app: &mut App) -> usize {
    to_mirror(app);
    open_slot(app, "Jersey designer");
    view(app)
        .picker
        .expect("the designer")
        .rows
        .iter()
        .position(|r| r.left == "Race number")
        .expect("the race number field")
}

/// The saved race number.
fn number(app: &App) -> u16 {
    app.world()
        .resource::<RiderProfiles>()
        .riding
        .look()
        .design
        .number
}

/// The number the rider in the room shows.
fn shown_number(app: &App) -> u16 {
    view(app).rider.expect("the rider").look.design.number
}

/// Out of the workshop; the number the server has for the rider then (what
/// every other rider gets).
fn number_on_the_server(app: &mut App) -> Option<u16> {
    for _ in 0..6 {
        if !view(app).open {
            break;
        }
        tap(app, KeyCode::Escape);
    }
    assert!(!view(app).open);
    frames(app, 15);
    let c = &app.world().resource::<ClientState>().0;
    // The server's own answer (`RiderBuild`), as the others get it.
    c.own_effect().and_then(|b| b.look).map(|l| l.design.number)
}

/// Bug 2026-12-24 "start numbers cannot be changed": since 4R a click on a
/// row of the jersey designer only selected it, and nothing else on the
/// panel could change or choose a value – with a mouse or a finger no
/// field could be changed at all. Now ‹ › step it, a press on the row (or
/// its √) chooses the preview, and the race number has on-screen keys.
#[test]
fn the_race_number_is_changed_with_the_pointer_alone() {
    use WorkshopPointerEvent as E;
    use ocw_render::workshop::NumberKey as K;
    let mut app = app();
    let row = open_designer(&mut app);
    // A press on the row opens the keys; 4 2 previews, OK chooses.
    point(&mut app, &[E::Row(row), E::RowClick(row)]);
    assert!(view(&app).picker.unwrap().keypad);
    point(&mut app, &[E::Key(K::Digit(4))]);
    // The pointer's way to the next key: off the row, over the gap.
    point(&mut app, &[E::RowLeave]);
    frames(&mut app, 15);
    point(&mut app, &[E::Key(K::Digit(2))]);
    assert_eq!((shown_number(&app), number(&app)), (42, 0), "a preview");
    point(&mut app, &[E::Key(K::Ok)]);
    assert_eq!((shown_number(&app), number(&app)), (42, 42), "chosen");
    let p = view(&app).picker.unwrap();
    assert!(!p.keypad && !p.rows[row].previewed);
    assert!(view(&app).caption.unwrap().contains("Race number 42"));
    // › previews; the pointer crosses other rows; √ (the row) chooses.
    point(&mut app, &[E::RowStep(row, 1), E::RowStep(row, 1)]);
    point(&mut app, &[E::RowLeave, E::Row(row - 1), E::RowLeave]);
    frames(&mut app, 15);
    assert_eq!((shown_number(&app), number(&app)), (44, 42));
    point(&mut app, &[E::RowClick(row)]);
    assert_eq!(number(&app), 44);
    // Back with the keys open: only they close, the number stays.
    point(&mut app, &[E::RowClick(row), E::Key(K::Digit(7)), E::Back]);
    let p = view(&app).picker.expect("still the designer");
    assert!(!p.keypad);
    assert_eq!((shown_number(&app), number(&app)), (44, 44));
    // The other fields of the designer the same way.
    let pattern = |app: &App| {
        app.world()
            .resource::<RiderProfiles>()
            .riding
            .look()
            .pattern
    };
    let before = pattern(&app);
    point(&mut app, &[E::RowStep(0, 1), E::RowClick(0)]);
    assert_ne!(pattern(&app), before);
    assert_eq!(number(&app), 44);
    // The server has it, so every other rider sees it.
    assert_eq!(number_on_the_server(&mut app), Some(44));
    // None again (an Esc too many had opened the ride's menu, which takes
    // the input).
    run(&mut app, "menu close");
    run(&mut app, "workshop.dress torso jersey-designer");
    frames(&mut app, 60);
    assert!(
        view(&app).picker.expect("the designer").rows[row]
            .right
            .starts_with("44")
    );
    point(
        &mut app,
        &[E::RowClick(row), E::Key(K::None), E::Key(K::Ok)],
    );
    assert_eq!((shown_number(&app), number(&app)), (0, 0));
    assert!(matches!(number_on_the_server(&mut app), None | Some(0)));
}

/// The race number typed on the keyboard: digits, Backspace (which goes
/// back everywhere else), Delete for none; a fourth digit is ignored; Esc
/// leaves without a change.
#[test]
fn the_race_number_is_typed_on_the_keyboard() {
    let mut app = app();
    let row = open_designer(&mut app);
    for _ in 0..row {
        tap(&mut app, KeyCode::ArrowDown);
    }
    for k in [KeyCode::Digit4, KeyCode::Numpad2, KeyCode::Digit7] {
        tap(&mut app, k);
    }
    tap(&mut app, KeyCode::Digit9);
    assert_eq!((shown_number(&app), number(&app)), (427, 0));
    tap(&mut app, KeyCode::Backspace);
    assert_eq!(shown_number(&app), 42, "a digit away, not back");
    tap(&mut app, KeyCode::Enter);
    frames(&mut app, 3);
    assert_eq!(number(&app), 42);
    // Typing again starts a new number; ← / → step.
    tap(&mut app, KeyCode::Digit8);
    tap(&mut app, KeyCode::ArrowRight);
    assert_eq!((shown_number(&app), number(&app)), (9, 42));
    tap(&mut app, KeyCode::Enter);
    frames(&mut app, 3);
    assert_eq!(number(&app), 9);
    tap(&mut app, KeyCode::Delete);
    assert_eq!((shown_number(&app), number(&app)), (0, 9));
    tap(&mut app, KeyCode::Enter);
    frames(&mut app, 3);
    assert_eq!(number(&app), 0, "none");
    tap(&mut app, KeyCode::Digit5);
    tap(&mut app, KeyCode::Escape);
    frames(&mut app, 3);
    assert_eq!((shown_number(&app), number(&app)), (0, 0));
    // Elsewhere Backspace still goes back.
    open_slot(&mut app, "Jersey designer");
    assert!(view(&app).picker.is_some());
    tap(&mut app, KeyCode::Backspace);
    assert!(view(&app).picker.is_none());
}

/// The race number with the gamepad: the D-pad steps by one, held it runs
/// – by one, then by tens – and stops at none; A chooses.
#[test]
fn the_race_number_is_run_through_with_the_gamepad() {
    use bevy::input::gamepad::{Gamepad, GamepadButton as B};
    let mut app = app();
    let row = open_designer(&mut app);
    let pad = app.world_mut().spawn(Gamepad::default()).id();
    let hold = |app: &mut App, b: B, n: usize| {
        app.world_mut()
            .get_mut::<Gamepad>(pad)
            .unwrap()
            .digital_mut()
            .press(b);
        for _ in 0..n {
            app.update();
            app.world_mut()
                .get_mut::<Gamepad>(pad)
                .unwrap()
                .digital_mut()
                .clear();
        }
        let mut g = app.world_mut().get_mut::<Gamepad>(pad).unwrap();
        g.digital_mut().release(b);
        app.update();
        app.world_mut()
            .get_mut::<Gamepad>(pad)
            .unwrap()
            .digital_mut()
            .clear();
        app.update();
    };
    for _ in 0..row {
        hold(&mut app, B::DPadDown, 1);
    }
    hold(&mut app, B::DPadRight, 1);
    assert_eq!((shown_number(&app), number(&app)), (1, 0));
    // Held 3 s (20 ms frames).
    hold(&mut app, B::DPadRight, 150);
    let n = shown_number(&app);
    assert!(n > 100 && n.is_multiple_of(10), "{n}");
    assert_eq!(number(&app), 0, "a preview");
    hold(&mut app, B::South, 1);
    frames(&mut app, 3);
    assert_eq!(number(&app), n);
    // Held to the left it stops at none.
    hold(&mut app, B::DPadLeft, 600);
    assert_eq!((shown_number(&app), number(&app)), (0, n));
    hold(&mut app, B::South, 1);
    frames(&mut app, 3);
    assert_eq!(number(&app), 0);
}

/// A rider without a profile (the default one) keeps the race number over
/// a restart, with the kit's colours in the garage: it was lost.
#[test]
fn the_default_riders_race_number_survives_a_restart() {
    use ocw_ui::workshop::wallet::{WalletStore, WalletTexts};
    #[derive(Default)]
    struct Kept(std::sync::Mutex<(Option<String>, Option<String>)>);
    impl WalletTexts for Kept {
        fn load(&self) -> (Option<String>, Option<String>) {
            self.0.lock().unwrap().clone()
        }
        fn save(&self, workshop: &str, ledger: &str) -> Result<(), String> {
            *self.0.lock().unwrap() = (Some(workshop.into()), Some(ledger.into()));
            Ok(())
        }
    }
    let store = WalletStore(std::sync::Arc::new(Kept::default()));
    let start = || app_on(Default::default(), Some(store.clone()));
    let mut app = start();
    run(&mut app, "kit.design --number 42 --socks #E53935");
    assert_eq!(number(&app), 42);
    let mut app = start();
    assert_eq!(number(&app), 42);
    run(&mut app, "kit.design --number none");
    assert_eq!(number(&start()), 0);
}

/// `character` sets the free choices; `workshop.mirror off` gives the
/// direct front view (low graphics quality).
#[test]
fn the_character_command_and_the_front_view() {
    let mut app = app();
    run(
        &mut app,
        "character --shape ample --skin 9 --hair 4 --hair-colour #B3482A --beard full \
         --body c --age 50s",
    );
    let c = app.world().resource::<RiderProfiles>().riding.character();
    assert_eq!(c.shape, ocw_core::BodyShape::Ample);
    assert_eq!((c.skin, c.hair, c.beard), (8, 3, 4));
    assert_eq!(
        (c.base, c.age),
        (ocw_core::BaseBody::C, ocw_core::Age::Fifties)
    );
    assert_eq!(c.hair_colour, Rgb(0xB3482A));
    // Outside the workshop it applies at once: the hello's look.
    let look = app.world().resource::<ClientState>().0.view(0.0, 1.0)[0]
        .look
        .unwrap();
    assert_eq!(look.character.skin, 8);
    run(&mut app, "character --skin 17");
    assert_eq!(
        app.world()
            .resource::<RiderProfiles>()
            .riding
            .character()
            .skin,
        8,
        "out of the palette: refused"
    );
    run(&mut app, "workshop.mirror off");
    to_mirror_front(&mut app);
    assert!(!view(&app).mirror);
}

fn to_mirror_front(app: &mut App) {
    run(app, "workshop open");
    choose(app, ocw_ui::workshop::model::RoomItem::Mirror);
    tap(app, KeyCode::Enter);
    frames(app, 50);
    tap(app, KeyCode::Enter);
    frames(app, 40);
    assert_eq!(
        scene(app).view(),
        camera::View::Dress {
            front: true,
            face: false,
            part: None,
        }
    );
}

/// The bench (spec 4D) in the app: `workshop plus` opens the catalogue on
/// the "+" hook; `bikes.buy` hangs the new bike there – the scene and the
/// view get a hook more –, `bikes.sell` frees it again.
#[test]
fn bikes_are_bought_onto_the_plus_hook_and_sold() {
    let mut app = app();
    run(&mut app, "hearts.grant 10000");
    run(&mut app, "workshop open");
    run(&mut app, "workshop plus");
    // The list shows as the camera lands at the hook.
    frames(&mut app, 30);
    let v = view(&app);
    assert!(v.plus_focused);
    let p = v.picker.expect("the catalogue");
    assert!(p.title.starts_with("The bench"), "{}", p.title);
    assert!(p.rows.len() <= 6);
    run(
        &mut app,
        "bikes.buy frame.road-aero.top --with groupset.road-electronic.mid --with wheels.road-alloy.mid",
    );
    frames(&mut app, 2);
    assert_eq!(scene(&app).bikes.len(), 8);
    assert_eq!(view(&app).bikes.len(), 8);
    assert_eq!(view(&app).bikes[7].profile, ProfileId::RoadAero);
    assert_eq!(view(&app).bikes[7].card[0], "Road - aero 2");
    assert_eq!(balance(&app), START + 10_000 - 5_279 - 1_817 - 600);
    // A starter bike is never sold; the bought one is.
    run(&mut app, "bikes.sell road");
    assert_eq!(scene(&app).bikes.len(), 8);
    run(&mut app, "bikes.sell road-aero-2");
    frames(&mut app, 2);
    assert_eq!(view(&app).bikes.len(), 7);
    assert!(balance(&app) > START + 10_000 - 5_279 - 1_817 - 600);
}

/// The kit's colours (spec 4C) go into the garage with `kit.design`, also
/// for the default rider without a rider profile; looks only.
#[test]
fn kit_colours_go_into_the_garage() {
    let mut app = app();
    let before = riding_parts(app.world(), "Rider", ProfileId::Road);
    run(&mut app, "kit.design --shorts #3949AB --gloves #E53935");
    let g = app
        .world()
        .resource::<WorkshopState>()
        .wallet
        .get("Rider")
        .unwrap()
        .clone();
    let c = g.kit_colours.expect("kept in the garage");
    assert_eq!(c.shorts.as_deref(), Some("#3949AB"));
    assert_eq!(c.gloves.as_deref(), Some("#E53935"));
    assert_eq!(c.shoes, None);
    let look = crate::settings::local_rider(app.world()).look();
    assert_eq!(look.design.gloves, Some(Rgb(0xE53935)));
    assert_eq!(riding_parts(app.world(), "Rider", ProfileId::Road), before);
}

/// The stand bike's variants as shown.
fn stand_variants(app: &App) -> Vec<String> {
    let v = view(app);
    let mut m = v.bikes[v.stand].variants.clone();
    m.sort();
    m
}

/// The bike stand's tiles in the app (spec 4B / 4G *Tiles*): the wheels'
/// tiles with thumbnails (keyed by part and paint), the gain against the
/// base part on the flat and the climb and the weight, the bike's line
/// under the title; the keyboard, the gamepad, the mouse and a tap move
/// the focus and preview on the stand bike at once, a tap opens the
/// dialog, Esc cancels it and then restores the fitted wheels.
#[test]
fn the_bike_stand_tiles_with_every_device() {
    use bevy::input::gamepad::{Gamepad, GamepadButton};
    let mut app = app();
    run(&mut app, "workshop open");
    tap(&mut app, KeyCode::Enter);
    frames(&mut app, 40);
    let wheels = ocw_assets::bikes::HOTSPOT_SLOTS
        .iter()
        .position(|s| *s == "wheels")
        .unwrap();
    while scene(&app).hotspot != wheels {
        tap(&mut app, KeyCode::KeyE);
    }
    let fitted = stand_variants(&app);
    tap(&mut app, KeyCode::Enter);
    frames(&mut app, 45);
    let p = view(&app).picker.expect("the wheels' picker");
    let t = p.tiles.expect("tiles");
    assert_eq!((t.cols, t.first), (3, 0));
    // Every tile (more than the two rows hold lie in a swiped row, 4G).
    assert_eq!((t.shown, t.rows), (p.rows.len(), 2));
    assert!(
        p.subtitle
            .as_deref()
            .is_some_and(|s| s.starts_with("This bike: ±0.0 % flat · ±0.0 % climb vs stock")),
        "{:?}",
        p.subtitle
    );
    for r in &p.rows {
        let Some(ocw_render::thumbs::ThumbKey::Part(k)) = r.thumb.as_ref() else {
            panic!("a part's thumbnail: {r:?}");
        };
        assert_eq!((k.profile, k.slot.as_str()), (ProfileId::Road, "wheels"));
        assert!(
            r.gain.contains(" flat · ") && r.gain.contains(" climb"),
            "{r:?}"
        );
        assert!(
            r.weight.ends_with(" g") || r.weight == "same weight",
            "{r:?}"
        );
    }
    // The base wheels: nothing; the carbon wheels: faster on both.
    assert_eq!(p.rows[0].gain, "±0.0 % flat · ±0.0 % climb");
    let carbon = p
        .rows
        .iter()
        .find(|r| {
            matches!(r.thumb.as_ref(), Some(ocw_render::thumbs::ThumbKey::Part(k)) if k.model == "wheel-carbon-50")
        })
        .expect("the top carbon wheels");
    assert!(
        carbon.gain.starts_with('+') && carbon.weight == "−650 g",
        "{carbon:?}"
    );
    assert!(
        p.detail
            .iter()
            .any(|l| l.starts_with("Against the base part: "))
    );
    // Regression (2026-11-17, the card ran out at the panel's bottom):
    // under the tiles the card starts with the benefit and the bike (the
    // name is on the focused tile), where parts count comes last, and what
    // the renderer shows of it is a part of it, in order, at 16:9 and 4:3.
    assert!(
        p.detail[0].starts_with("Benefit:") || p.detail[0].starts_with("On the bike now"),
        "{:?}",
        p.detail
    );
    assert!(p.detail.iter().all(|l| *l != p.rows[p.focus].left));
    assert_eq!(
        p.detail.last().map(String::as_str),
        Some(picker::WHERE_PARTS_COUNT)
    );
    for aspect in [16.0 / 9.0, 4.0 / 3.0] {
        let shown = ocw_render::workshop::fitted_card(&p, aspect);
        assert!(!shown.is_empty(), "{aspect}");
        let mut rest = p.detail.iter();
        assert!(
            shown.iter().all(|l| rest.any(|d| d == l)),
            "{aspect}: {shown:?}"
        );
    }
    // Keyboard: → previews the next tile on the stand bike.
    tap(&mut app, KeyCode::ArrowRight);
    assert_eq!(view(&app).picker.unwrap().focus, 1);
    assert_ne!(stand_variants(&app), fitted, "the preview");
    // Gamepad: the pad's ↓ one row down.
    let pad = app.world_mut().spawn(Gamepad::default()).id();
    app.world_mut()
        .get_mut::<Gamepad>(pad)
        .unwrap()
        .digital_mut()
        .press(GamepadButton::DPadDown);
    app.update();
    {
        let mut g = app.world_mut().get_mut::<Gamepad>(pad).unwrap();
        g.digital_mut().release(GamepadButton::DPadDown);
        g.digital_mut().clear();
    }
    app.update();
    assert_eq!(view(&app).picker.unwrap().focus, 4);
    // Mouse hover over tile 2, then a tap / click on tile 1: the dialog.
    app.world_mut()
        .resource_mut::<WorkshopPointer>()
        .0
        .push(WorkshopPointerEvent::Row(2));
    frames(&mut app, 2);
    assert_eq!(view(&app).picker.unwrap().focus, 2);
    app.world_mut()
        .resource_mut::<WorkshopPointer>()
        .0
        .push(WorkshopPointerEvent::RowClick(1));
    frames(&mut app, 45);
    let p = view(&app).picker.unwrap();
    assert_eq!(p.focus, 1);
    assert!(p.dialog.is_some(), "apply asks first");
    // Esc: the dialog goes, the preview stays; Esc again restores.
    tap(&mut app, KeyCode::Escape);
    let p = view(&app).picker.expect("still the picker");
    assert!(p.dialog.is_none());
    assert_ne!(stand_variants(&app), fitted);
    tap(&mut app, KeyCode::Escape);
    frames(&mut app, 2);
    assert!(view(&app).picker.is_none());
    assert_eq!(stand_variants(&app), fitted, "cancel restores");
}

/// The account's workshop (spec 14 Phase 4, 4O): signed in, the workshop
/// is the account's – its 1,000 ♥ and folding starter bike, not the local test
/// wallet – a purchase is sent and answered without blocking a frame, and
/// signed out the local wallet is back, marked local; offline the
/// workshop is read-only (Q20 (a)).
#[test]
fn signed_in_the_workshop_is_the_accounts() {
    let dev = ocw_test_issuer::TestIssuer::start().unwrap();
    let dir = std::env::temp_dir().join(format!("ocw-ws-account-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    fn browser(url: &str) -> Result<(), String> {
        let url = url.to_owned();
        std::thread::spawn(move || {
            let _ = ocw_test_issuer::TestBrowser::new().open(&url);
        });
        Ok(())
    }
    let mut app = app();
    // The app rides locally in Training mode (3.2.4 Q4); signed in, the
    // account's workshop takes over all the same (a regression: it once
    // stayed on Training mode's free garage).
    app.insert_resource(PlayMode::Training);
    app.init_resource::<ocw_ui::menu::AccountMenu>()
        .add_plugins(crate::account::AccountPlugin {
            issuer: Some(dev.issuer.clone()),
            file: Some(dir.join("account.json")),
            open_url: Some(browser),
            data_dir: Some(dir.clone()),
        });
    let local = balance(&app);
    let label = |app: &App| {
        let s = app.world().resource::<WorkshopState>();
        balance_label(s, s.wallet.balance("Rider"))
    };
    assert!(label(&app).contains("local test wallet"), "{}", label(&app));
    let wait = |app: &mut App, what: &str, done: &dyn Fn(&App) -> bool| {
        for _ in 0..600 {
            app.update();
            if done(app) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("timed out waiting for {what}");
    };
    let logged = |app: &App, needle: &str| {
        app.world()
            .resource::<ConsoleState>()
            .log()
            .iter()
            .any(|l| l.contains(needle))
    };
    run(&mut app, "account signin google");
    wait(&mut app, "the account's workshop", &|a| {
        a.world().resource::<WorkshopState>().wallet.is_account()
    });
    assert_eq!(balance(&app), ocw_account_api::START_HEARTS);
    assert!(label(&app).ends_with("· account"), "{}", label(&app));
    {
        let s = app.world().resource::<WorkshopState>();
        let g = s.wallet.get("Rider").unwrap();
        // Every profile's free starter bike (the user, 2026-12-05: "show
        // all the other bikes from the beginning"), the folding one on
        // the stand.
        assert_eq!(g.bikes.len(), 7, "every starter bike");
        assert!(g.bikes.iter().all(|b| b.starter));
        assert!(g.items.is_empty());
    }
    // The workshop opened signed in shows every bike from its first frame
    // and keeps them when the backend's answer to the opening's sync
    // comes (the user, 2026-12-05: "the other bikes are quickly shown when
    // the room opens and are then later hidden") – also when the cached
    // garage is one stored with only its starter bike (a backend of
    // before 2026-12-05).
    {
        let stored = ocw_account_api::workshop::WorkshopState {
            account: "acc".into(),
            hearts: balance(&app),
            garage: ocw_account_api::workshop::Garage::stand_only("Rider"),
            ledger: Vec::new(),
            at: 0,
        };
        {
            let mut s = app.world_mut().resource_mut::<WorkshopState>();
            s.wallet.adopt("Rider", &stored);
            s.wallet.account.as_mut().unwrap().synced_at = 0;
        }
        tap(&mut app, KeyCode::Escape);
        for _ in 0..3 {
            tap(&mut app, KeyCode::ArrowDown);
        }
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::Enter);
        let mut first: Option<(Vec<String>, Vec<ProfileId>)> = None;
        for frame in 0..300 {
            app.update();
            if frame == 0 {
                let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
                keys.release(KeyCode::Enter);
                keys.clear();
            }
            let v = view(&app);
            if !v.open {
                assert!(first.is_none(), "the workshop closed at frame {frame}");
                continue;
            }
            let now = (
                scene(&app).bikes.clone(),
                v.bikes.iter().map(|b| b.profile).collect::<Vec<_>>(),
            );
            match &first {
                None => {
                    assert_eq!(now.0.len(), 7, "every bike in the first frame: {now:?}");
                    assert_eq!(now.1.len(), 7, "every bike drawn in the first frame");
                    assert_eq!(
                        scene(&app).bikes[scene(&app).stand],
                        ocw_account_api::workshop::STARTER_BIKE
                    );
                    first = Some(now);
                }
                Some(f) => assert_eq!(&now, f, "frame {frame}: no bike pops in or out"),
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(first.is_some(), "the workshop opened");
        assert!(
            app.world()
                .resource::<WorkshopState>()
                .wallet
                .account
                .as_ref()
                .is_some_and(|a| a.synced_at > 0),
            "the backend answered the opening's sync meanwhile"
        );
        tap(&mut app, KeyCode::Escape);
        tap(&mut app, KeyCode::Escape);
        frames(&mut app, 3);
        assert!(!view(&app).open);
    }
    // A new account (the user, 2026-12-01): 1,000 ♥, the folding bike on
    // the stand and ridden.
    assert_eq!(balance(&app), 1_000);
    {
        let s = app.world().resource::<WorkshopState>();
        let g = s.wallet.get("Rider").unwrap();
        assert_eq!(g.active_bike().profile(), ProfileId::Folding);
    }
    frames(&mut app, 3);
    assert_eq!(
        app.world().resource::<RiderProfiles>().riding.bike(),
        ProfileId::Folding,
        "rides the account's folding bike"
    );
    // A purchase: sent at once, answered later.
    run(&mut app, "workshop.buy computer.top");
    assert!(logged(&app, "sent to your account"));
    wait(&mut app, "the purchase", &|a| {
        balance(a) == ocw_account_api::START_HEARTS - 660
    });
    {
        let s = app.world().resource::<WorkshopState>();
        let g = s.wallet.get("Rider").unwrap();
        assert_eq!(g.items.len(), 1);
        assert_eq!(g.items[0].part, "computer.top");
    }
    // A cap, worn at once.
    run(&mut app, "workshop.buy cap.cotton.entry");
    wait(&mut app, "the cap", &|a| {
        balance(a) == ocw_account_api::START_HEARTS - 690
    });
    // A second device (a fresh desktop profile, its own data folder)
    // signs in to the same account: the same items, worn kit, bike and
    // hearts, from the backend - nothing from the first app's files.
    {
        let dir2 = dir.with_extension("second");
        let _ = std::fs::remove_dir_all(&dir2);
        let mut second = self::app();
        second.insert_resource(PlayMode::Training);
        second
            .init_resource::<ocw_ui::menu::AccountMenu>()
            .add_plugins(crate::account::AccountPlugin {
                issuer: Some(dev.issuer.clone()),
                file: Some(dir2.join("account.json")),
                open_url: Some(browser),
                data_dir: Some(dir2.clone()),
            });
        run(&mut second, "account signin google");
        wait(&mut second, "the second device's workshop", &|a| {
            a.world().resource::<WorkshopState>().wallet.is_account()
        });
        let ws = |a: &App| {
            let s = a.world().resource::<WorkshopState>();
            let g = s.wallet.get("Rider").unwrap().clone();
            (s.wallet.balance("Rider"), g)
        };
        let (h1, g1) = ws(&app);
        let (h2, g2) = ws(&second);
        assert_eq!(h2, ocw_account_api::START_HEARTS - 690);
        assert_eq!(h1, h2);
        // (The metres ridden locally since the last sync are the first
        // app's own count until its next ride upload: compare the rest.)
        let items = |g: &ocw_ui::workshop::wallet::Garage| {
            g.items
                .iter()
                .map(|i| (i.id, i.part.clone(), i.paid, i.bought.clone(), i.with))
                .collect::<Vec<_>>()
        };
        assert_eq!(items(&g2), items(&g1), "the same items");
        assert_eq!(g2.kit, g1.kit, "the same worn kit");
        assert_eq!(g2.bikes, g1.bikes, "the same bikes and parts");
        assert_eq!(g2.active, g1.active);
        assert_eq!(g2.active_bike().profile(), ProfileId::Folding);
        assert!(g2.items.iter().any(|i| i.part == "computer.top"));
        assert!(g2.items.iter().any(|i| i.part == "cap.cotton.entry"));
        let _ = std::fs::remove_dir_all(&dir2);
    }
    // Refused by the backend: too expensive; the balance stays.
    run(&mut app, "bikes.buy frame.tt.top");
    wait(&mut app, "the refusal", &|a| logged(a, "more needed"));
    assert_eq!(balance(&app), ocw_account_api::START_HEARTS - 690);
    // Repairs go to the account (4O part 4): nothing to repair yet.
    run(&mut app, "workshop.repair all");
    wait(&mut app, "the repair's answer", &|a| {
        logged(a, "needs no repair")
    });
    // Not with an account yet.
    run(&mut app, "bikes.hang 1");
    assert!(logged(&app, "not available with an account"));
    // Offline: read-only.
    app.world_mut()
        .resource_mut::<WorkshopState>()
        .wallet
        .account
        .as_mut()
        .unwrap()
        .online = false;
    assert!(label(&app).contains("offline (read-only)"));
    run(&mut app, "workshop.sell 1");
    assert!(logged(&app, "offline: buying and selling wait"));
    // The cache file for riding offline.
    assert!(
        std::fs::read_dir(dir.join("accounts")).unwrap().any(|d| d
            .unwrap()
            .path()
            .join("workshop.json")
            .exists())
    );
    // Signed out: the local test wallet again.
    run(&mut app, "account signout");
    wait(&mut app, "the local wallet", &|a| {
        !a.world().resource::<WorkshopState>().wallet.is_account()
    });
    assert_eq!(balance(&app), local);
    assert!(label(&app).contains("local test wallet"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Regression (paid twice): the answer to a repair, a purchase or a sale is
/// lost on the way. The app asks again with the same key, and after it gave
/// up so does the same button: booked once. Pressed on purpose afterwards,
/// it is another one.
#[test]
fn signed_in_a_lost_answer_never_pays_twice() {
    use ocw_account_api::workshop::Reason;
    use ocw_test_issuer::Fault::{AnswerLost, Expired, Refused, RequestLost};
    let dev = ocw_test_issuer::TestIssuer::start().unwrap();
    let dir = std::env::temp_dir().join(format!("ocw-ws-lost-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    fn browser(url: &str) -> Result<(), String> {
        let url = url.to_owned();
        std::thread::spawn(move || {
            let _ = ocw_test_issuer::TestBrowser::new().open(&url);
        });
        Ok(())
    }
    let mut app = app();
    app.init_resource::<ocw_ui::menu::AccountMenu>()
        .add_plugins(crate::account::AccountPlugin {
            issuer: Some(dev.issuer.clone()),
            file: Some(dir.join("account.json")),
            open_url: Some(browser),
            data_dir: Some(dir.clone()),
        });
    let wait = |app: &mut App, what: &str, done: &dyn Fn(&App) -> bool| {
        for _ in 0..600 {
            app.update();
            if done(app) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("timed out waiting for {what}");
    };
    // (online, nothing on its way)
    let idle = |a: &App| {
        let s = a.world().resource::<WorkshopState>();
        s.wallet.account.as_ref().is_some_and(|v| v.online) && !s.waiting()
    };
    // The workshop left and opened again fetches the garage. (The app
    // starts in it.)
    let fetch = |app: &mut App| {
        run(app, "workshop close");
        wait(app, "the workshop left", &|a| !view(a).open);
        // (Leaving it opens the menu.)
        frames(app, 5);
        run(app, "menu close");
        run(app, "workshop open");
        wait(app, "the garage", &idle);
    };
    let to_the_wheels = |app: &mut App| {
        let w = scene(app);
        assert_eq!(w.bikes[w.stand], "road");
        tap(app, KeyCode::Enter);
        frames(app, 45);
        let wheels = ocw_assets::bikes::HOTSPOT_SLOTS
            .iter()
            .position(|s| *s == "wheels")
            .unwrap();
        for _ in ocw_assets::bikes::HOTSPOT_SLOTS {
            if scene(app).hotspot == wheels {
                break;
            }
            tap(app, KeyCode::KeyE);
        }
        let w = scene(app);
        assert_eq!(w.hotspot, wheels, "the wheels, from {:?}", w.view());
        tap(app, KeyCode::Enter);
        frames(app, 45);
    };
    let press = |app: &mut App, button: &str| {
        let click = |app: &mut App, e| {
            app.world_mut().resource_mut::<WorkshopPointer>().0.push(e);
            frames(app, 3);
        };
        let cat = ocw_assets::shipped::catalogue();
        let entry = &cat.get("wheels.road-alloy.entry").unwrap().name;
        for row in 0..view(app).picker.expect("the wheels' tiles").rows.len() {
            click(app, WorkshopPointerEvent::RowClick(row));
            let Some(d) = view(app).picker.and_then(|p| p.dialog) else {
                continue;
            };
            if let Some(i) = d.buttons.iter().position(|b| b.starts_with(button))
                && (button != "Buy" || d.title.contains(entry.as_str()))
            {
                click(app, WorkshopPointerEvent::Button(i));
                return;
            }
            tap(app, KeyCode::Escape);
        }
        panic!("no button {button}");
    };
    let booked = |r: Reason| dev.with_garage(|_, l| l.iter().filter(|e| e.reason == r).count());
    let hearts_left = || dev.with_garage(|_, l| l.iter().map(|e| e.delta).sum::<i64>());
    let damaged = |a: &App| {
        let s = a.world().resource::<WorkshopState>();
        !s.wallet
            .get("Rider")
            .unwrap()
            .active_bike()
            .damaged()
            .is_empty()
    };
    let lines = |a: &App, what: &str| {
        let log = a.world().resource::<ConsoleState>().log();
        log.iter().filter(|l| l.contains(what)).count()
    };
    let gave_up = "workshop: No answer from your account";
    // The road bike on the stand, its front wheel broken by a ride.
    let damage = || {
        dev.with_garage(|g, _| {
            assert_eq!(g.active, "road");
            let b = g.bike_mut(&g.active.clone()).unwrap();
            b.condition.insert("front_wheel".into(), 600);
        });
    };
    run(&mut app, "account signin google");
    wait(&mut app, "the account's workshop", &idle);
    // A new account starts on the folding bike. Select the road bike in
    // the client before opening the workshop on it. A later sync of the
    // garage does not swap the bike already on the stand.
    run(&mut app, "bikes.select road");
    wait(&mut app, "the road bike", &|a| {
        idle(a)
            && a.world()
                .resource::<WorkshopState>()
                .wallet
                .get("Rider")
                .unwrap()
                .active
                == "road"
    });
    for (button, reason) in [
        ("Repair", Reason::Repair),
        ("Buy", Reason::Purchase),
        ("Sell", Reason::Sale),
    ] {
        let ready = |app: &mut App| {
            if reason == Reason::Repair {
                damage();
            }
            fetch(app);
            if reason == Reason::Repair {
                wait(app, "the damage", &damaged);
            }
            to_the_wheels(app);
        };
        // Booked, the answer lost: the app asks again by itself.
        ready(&mut app);
        let before = hearts_left();
        dev.workshop_keys();
        if reason == Reason::Purchase {
            dev.workshop_faults([AnswerLost, Expired]);
        } else {
            dev.workshop_faults([AnswerLost]);
        }
        press(&mut app, button);
        wait(&mut app, "the answer", &|a| idle(a) && balance(a) != before);
        let keys = dev.workshop_keys();
        let n = if reason == Reason::Purchase { 3 } else { 2 };
        assert!(
            keys.len() == n && keys.iter().all(|k| k == &keys[0]),
            "{button}: {keys:?}"
        );
        assert_eq!(booked(reason), 1, "{button}: booked twice");
        assert_eq!(balance(&app), hearts_left(), "{button}");
        // Another one on purpose, and nothing arrives: the app gives up,
        // the garage shows nothing done, the rider presses again.
        ready(&mut app);
        let before = hearts_left();
        dev.workshop_faults([RequestLost, RequestLost, RequestLost]);
        press(&mut app, button);
        let had = lines(&app, gave_up);
        wait(&mut app, "giving up", &|a| {
            idle(a) && lines(a, gave_up) > had
        });
        assert_eq!((booked(reason), hearts_left()), (1, before), "{button}");
        fetch(&mut app);
        to_the_wheels(&mut app);
        press(&mut app, button);
        wait(&mut app, "the second one", &|a| {
            idle(a) && balance(a) != before
        });
        let again = dev.workshop_keys();
        assert!(
            again.len() == 4 && again.iter().all(|k| *k == again[0]),
            "{button}: {again:?}"
        );
        assert_ne!(again[0], keys[0], "{button}: another one, another key");
        assert_eq!(booked(reason), 2, "{button}");
        assert_eq!(balance(&app), hearts_left(), "{button}");
    }
    // Refused: the next try is a new one.
    fetch(&mut app);
    to_the_wheels(&mut app);
    let before = hearts_left();
    dev.workshop_faults([Refused("The workshop is closed.".into())]);
    press(&mut app, "Buy");
    wait(&mut app, "the refusal", &|a| {
        idle(a) && lines(a, "The workshop is closed.") > 0
    });
    assert_eq!((booked(Reason::Purchase), hearts_left()), (2, before));
    fetch(&mut app);
    to_the_wheels(&mut app);
    press(&mut app, "Buy");
    wait(&mut app, "the purchase", &|a| {
        idle(a) && balance(a) != before
    });
    let keys = dev.workshop_keys();
    assert!(keys.len() == 2 && keys[0] != keys[1], "{keys:?}");
    assert_eq!(booked(Reason::Purchase), 3);
    run(&mut app, "account signout");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Opens the dressing room's tab named `slot` (any section) by clicks.
fn open_slot(app: &mut App, slot: &str) {
    let n = view(app).tabs.expect("the tabs").sections.len();
    for s in 0..n {
        app.world_mut()
            .resource_mut::<WorkshopPointer>()
            .0
            .push(WorkshopPointerEvent::Section(s));
        frames(app, 2);
        let tabs = view(app).tabs.unwrap();
        if let Some(i) = tabs.slots.iter().position(|t| t == slot) {
            app.world_mut()
                .resource_mut::<WorkshopPointer>()
                .0
                .push(WorkshopPointerEvent::Tab(i));
            frames(app, 45);
            return;
        }
    }
    panic!("no tab {slot:?}");
}

/// The feminine bodies and the kit's cut in the dressing room (spec 14
/// Phase 4, 4S F2, 4R): the base body's five tiles show a picture and a
/// name (Body A …); hovering a tile only previews it, a press applies it
/// (and keeps it in the rider); the jersey designer's *Cut* row, selected
/// by a click, steps auto → standard → women's with → and Confirm applies
/// it – on any body.
#[test]
fn a_feminine_body_and_the_womens_cut_are_chosen_by_a_press() {
    use ocw_core::{BaseBody, KitCut};
    let mut app = app();
    to_mirror(&mut app);
    open_slot(&mut app, "Base body");
    let p = view(&app).picker.expect("the base bodies");
    assert_eq!(p.rows.len(), BaseBody::ALL.len());
    assert!(
        p.rows.iter().all(|r| r.left.starts_with("Body ")),
        "named: {:?}",
        p.rows.iter().map(|r| &r.left).collect::<Vec<_>>()
    );
    let curvy = BaseBody::ALL
        .iter()
        .position(|b| *b == BaseBody::BCurvy)
        .unwrap();
    let riding = |app: &App| app.world().resource::<RiderProfiles>().riding.look();
    // A hover previews only (4R).
    app.world_mut()
        .resource_mut::<WorkshopPointer>()
        .0
        .push(WorkshopPointerEvent::Row(curvy));
    frames(&mut app, 3);
    assert_eq!(
        riding(&app).character.base,
        BaseBody::A,
        "a hover only previews"
    );
    // A press applies it.
    app.world_mut()
        .resource_mut::<WorkshopPointer>()
        .0
        .push(WorkshopPointerEvent::RowClick(curvy));
    frames(&mut app, 3);
    let look = riding(&app);
    assert_eq!(look.character.base, BaseBody::BCurvy);
    assert!(
        ocw_assets::figure::Figure::of(&look).women_cut,
        "the automatic cut on a feminine body is the women's"
    );
    // The cut in the jersey designer: back to body A first (any body may
    // wear either cut).
    run(&mut app, "character --body a");
    open_slot(&mut app, "Jersey designer");
    let p = view(&app).picker.expect("the jersey designer");
    let cut = p
        .rows
        .iter()
        .position(|r| r.left == "Cut")
        .expect("the cut's row");
    // A click selects the row (4R P1: it no longer steps the value); → twice
    // previews auto → standard → women's.
    app.world_mut()
        .resource_mut::<WorkshopPointer>()
        .0
        .push(WorkshopPointerEvent::RowClick(cut));
    frames(&mut app, 2);
    for _ in 0..2 {
        tap(&mut app, KeyCode::ArrowRight);
    }
    assert_eq!(
        riding(&app).design.cut,
        KitCut::Auto,
        "a preview until Confirm"
    );
    tap(&mut app, KeyCode::Enter);
    frames(&mut app, 3);
    let look = riding(&app);
    assert_eq!(look.design.cut, KitCut::Women);
    assert_eq!(look.character.base, BaseBody::A);
    assert!(ocw_assets::figure::Figure::of(&look).women_cut);
}

/// The face's female-to-male slider and the make-up in the dressing room
/// (spec 14 Phase 4, 4S F3, 4R): the slider's eleven tiles start on the
/// male end (today's face); arrows only move the preview, Enter applies;
/// the lip colour's and the eyeliner's tiles (none first, then the
/// colours) preview on a hover and apply on a press – kept in the rider.
#[test]
fn the_face_slider_and_the_makeup_are_chosen_by_a_press() {
    use ocw_core::character::{EYELINERS, FACE_SLIDER_MALE, LIP_MAKEUP};
    let mut app = app();
    to_mirror(&mut app);
    let riding = |app: &App| app.world().resource::<RiderProfiles>().riding.look();
    assert_eq!(riding(&app).character.face_slider, FACE_SLIDER_MALE);
    open_slot(&mut app, "Female to male");
    let p = view(&app).picker.expect("the slider's tiles");
    assert_eq!(p.rows.len(), usize::from(FACE_SLIDER_MALE) + 1);
    for _ in 0..3 {
        tap(&mut app, KeyCode::ArrowLeft);
        frames(&mut app, 2);
    }
    assert_eq!(
        riding(&app).character.face_slider,
        FACE_SLIDER_MALE,
        "arrows only preview"
    );
    tap(&mut app, KeyCode::Enter);
    frames(&mut app, 3);
    assert_eq!(riding(&app).character.face_slider, FACE_SLIDER_MALE - 3);
    // The lip colour: a hover previews, a press applies.
    open_slot(&mut app, "Lip colour");
    let p = view(&app).picker.expect("the lip colours");
    assert_eq!(p.rows.len(), LIP_MAKEUP.len() + 1);
    let red = 1 + LIP_MAKEUP.iter().position(|(n, _)| *n == "Red").unwrap();
    app.world_mut()
        .resource_mut::<WorkshopPointer>()
        .0
        .push(WorkshopPointerEvent::Row(red));
    frames(&mut app, 3);
    assert_eq!(
        riding(&app).character.lip_makeup,
        0,
        "a hover only previews"
    );
    app.world_mut()
        .resource_mut::<WorkshopPointer>()
        .0
        .push(WorkshopPointerEvent::RowClick(red));
    frames(&mut app, 3);
    assert_eq!(riding(&app).character.lip_makeup, red as u8);
    // The eyeliner.
    open_slot(&mut app, "Eyeliner");
    let p = view(&app).picker.expect("the eyeliners");
    assert_eq!(p.rows.len(), EYELINERS.len() + 1);
    app.world_mut()
        .resource_mut::<WorkshopPointer>()
        .0
        .push(WorkshopPointerEvent::Row(2));
    frames(&mut app, 3);
    assert_eq!(riding(&app).character.eyeliner, 0, "a hover only previews");
    app.world_mut()
        .resource_mut::<WorkshopPointer>()
        .0
        .push(WorkshopPointerEvent::RowClick(2));
    frames(&mut app, 3);
    let c = riding(&app).character;
    assert_eq!((c.face_slider, c.lip_makeup, c.eyeliner), (7, red as u8, 2));
    assert_eq!(c.liner_colour(), Some(EYELINERS[1].1));
}

/// The fringe, the hair tie and the F4 hair styles in the dressing room
/// (spec 14 Phase 4, 4S F4, 4R): the hair's tiles hold all 29 styles; a
/// hover on a style or a tie colour only previews, a press applies – kept
/// in the rider; the fringe's two tiles switch it.
#[test]
fn the_f4_hair_the_fringe_and_the_hair_tie_are_chosen_by_a_press() {
    use ocw_core::character::{HAIR_STYLES, HAIR_TIES};
    let mut app = app();
    to_mirror(&mut app);
    let riding = |app: &App| app.world().resource::<RiderProfiles>().riding.look();
    let before = riding(&app).character;
    open_slot(&mut app, "Hair");
    let p = view(&app).picker.expect("the hair styles");
    assert_eq!(p.rows.len(), HAIR_STYLES.len());
    let boxer = HAIR_STYLES
        .iter()
        .position(|s| *s == "Boxer braids")
        .unwrap();
    let pointer = |app: &mut App, e: WorkshopPointerEvent| {
        app.world_mut().resource_mut::<WorkshopPointer>().0.push(e);
        frames(app, 3);
    };
    pointer(&mut app, WorkshopPointerEvent::Row(boxer));
    assert_eq!(
        riding(&app).character.hair,
        before.hair,
        "a hover only previews"
    );
    pointer(&mut app, WorkshopPointerEvent::RowClick(boxer));
    assert_eq!(riding(&app).character.hair, boxer as u8);
    // The hair tie: none of its own first (the hair's colour, darker).
    open_slot(&mut app, "Hair tie");
    let p = view(&app).picker.expect("the hair ties");
    assert_eq!(p.rows.len(), HAIR_TIES.len());
    let pink = HAIR_TIES.iter().position(|(n, _)| *n == "Pink").unwrap();
    pointer(&mut app, WorkshopPointerEvent::Row(pink));
    assert_eq!(riding(&app).character.hair_tie, 0, "a hover only previews");
    pointer(&mut app, WorkshopPointerEvent::RowClick(pink));
    assert_eq!(riding(&app).character.hair_tie, pink as u8);
    // The fringe: off, then on by a press.
    open_slot(&mut app, "Fringe");
    let p = view(&app).picker.expect("the fringe's tiles");
    assert_eq!(p.rows.len(), 2);
    pointer(&mut app, WorkshopPointerEvent::Row(1));
    assert!(!riding(&app).character.fringe, "a hover only previews");
    pointer(&mut app, WorkshopPointerEvent::RowClick(1));
    let c = riding(&app).character;
    assert!(c.fringe);
    assert_eq!((c.hair, c.hair_tie), (boxer as u8, pink as u8));
}
