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
use ocw_render::workshop_page::{BlockView, BoxView, Look, PageView, Target, Tone};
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

/// The open panel.
fn page(app: &App) -> PageView {
    view(app).page.expect("the panel is open")
}

/// The open page's title.
fn title(app: &App) -> Option<String> {
    view(app).page.and_then(|p| p.title)
}

/// The box under the page.
fn the_box(app: &App) -> BoxView {
    page(app).buy.expect("a box")
}

/// Presses `t` with the pointer, as the panel reports it.
fn press(app: &mut App, t: Target) {
    point(app, &[WorkshopPointerEvent::Page(t)]);
}

fn hover(app: &mut App, t: Option<Target>) {
    point(app, &[WorkshopPointerEvent::PageHover(t)]);
}

/// The choice whose name starts with `name` (a colour square: `#…`) on the
/// sheet that shows, and the word under it.
fn card(p: &PageView, name: &str) -> Option<(Target, String, Tone)> {
    p.blocks.iter().find_map(|b| {
        let (group, cards, squares) = match b {
            BlockView::Pictures { group, cards, .. } => (*group, cards, None),
            BlockView::Colours {
                group,
                items,
                squares,
                ..
            } => (*group, items, Some(squares)),
            _ => return None,
        };
        let c = cards.iter().find(|c| c.name.starts_with(name));
        let c = c.map(|c| (c.at, c.word.clone(), c.tone));
        let q = squares.into_iter().flatten();
        let mut q = q.filter(|q| q.colour.to_string() == name);
        c.or_else(|| {
            q.next().map(|q| {
                (
                    q.at,
                    String::new(),
                    if q.on { Tone::On } else { Tone::Plain },
                )
            })
        })
        .map(|(at, word, tone)| (Target::Choice { group, at }, word, tone))
    })
}

/// The choice `name`: leafs through the sheets to it.
fn find(app: &mut App, name: &str) -> (Target, String, Tone) {
    for _ in 0..12 {
        let p = page(app);
        if let Some(c) = card(&p, name) {
            return c;
        }
        let more = p.blocks.iter().filter_map(|b| match b {
            BlockView::Pictures {
                group,
                sheet: (_, of),
                ..
            } if *of > 1 => Some(*group),
            _ => None,
        });
        for group in more.collect::<Vec<_>>() {
            press(app, Target::Sheet { group, by: 1 });
        }
    }
    panic!("no {name:?} on {:#?}", page(app).targets());
}

/// The value whose title is `title`: its target and what it says.
fn value(app: &App, title: &str) -> (Target, String) {
    let find = |b: &BlockView| match b {
        BlockView::Value {
            group,
            title: t,
            value,
            ..
        } if t == title => Some((Target::Value(*group), value.clone())),
        _ => None,
    };
    let p = page(app);
    p.blocks
        .iter()
        .find_map(find)
        .unwrap_or_else(|| panic!("no {title:?} on {:#?}", p.targets()))
}

/// Steps a value by `by` with its − and +.
fn step(app: &mut App, title: &str, by: i32) {
    let (Target::Value(group), _) = value(app, title) else {
        unreachable!()
    };
    for _ in 0..by.abs() {
        press(
            app,
            Target::Step {
                group,
                by: by.signum(),
            },
        );
    }
}

/// The rows of the open tab's list, by name.
fn row(app: &App, name: &str) -> Target {
    let rows = page(app).list;
    let i = rows.iter().position(|r| r.name == name);
    Target::Row(i.unwrap_or_else(|| panic!("no {name:?} in {rows:#?}")))
}

/// Taps `key` until the marker is on `t`.
fn go_to(app: &mut App, key: KeyCode, t: Target) {
    for _ in 0..24 {
        if view(app).page_focus.map(|f| f.0) == Some(t) {
            return;
        }
        tap(app, key);
    }
    panic!("{t:?} not reached: {:?}", view(app).page_focus);
}

fn open_page(app: &mut App, name: &str) {
    run(app, &format!("workshop.page {name}"));
    frames(app, 45);
}

/// The other way back: Esc until the workshop is left.
fn leave(app: &mut App) {
    for _ in 0..6 {
        if !view(app).open {
            break;
        }
        tap(app, KeyCode::Escape);
    }
    assert!(!view(app).open);
    frames(app, 10);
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
    assert_eq!(page(&app).hearts, "1,000 ♥");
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
    // At the bike's list, the bike beside it.
    let p = page(&app);
    assert_eq!((p.tabs.1, &p.title), (0, &None));
    assert_eq!(p.hearts, "1,000 ♥");
    assert!(v.rider.is_none());
    assert!(!app.world().resource::<ocw_render::menu::MenuView>().open);
    assert_eq!(
        *app.world().resource::<InputContext>(),
        InputContext::Workshop
    );
    // The ride goes on under it in autodrive.
    let c = &app.world().resource::<ClientState>().0;
    assert!(c.autodrive() && c.steering_held());
    // Esc in the list leaves to the menu's top page; the ride's
    // steering comes back.
    tap(&mut app, KeyCode::Escape);
    frames(&mut app, 3);
    assert!(!view(&app).open);
    let menu = app.world().resource::<ocw_render::menu::MenuView>().clone();
    assert!(menu.open && menu.title == "Open Cycling World", "{menu:?}");
    // Next time it opens at the tab left last.
    run(&mut app, "menu close");
    run(&mut app, "workshop.page rider");
    leave(&mut app);
    run(&mut app, "menu close");
    run(&mut app, "workshop open");
    assert_eq!(page(&app).tabs.1, 2, "the Rider's list");
    assert!(view(&app).rider.is_some());
}

/// *Room* with the keys: from the first row up to the tabs, → to *Room*,
/// Enter; the arrows to a bike of the wall, Enter puts it onto the stand;
/// Esc from the room is the panel; leaving applies the bike.
#[test]
fn a_bike_of_the_wall_with_the_keyboard() {
    let mut app = app();
    run(&mut app, "workshop open");
    go_to(&mut app, KeyCode::ArrowUp, Target::Tab(0));
    go_to(&mut app, KeyCode::ArrowRight, Target::Room);
    tap(&mut app, KeyCode::Enter);
    frames(&mut app, 50);
    let v = view(&app);
    assert_eq!(scene(&app).view(), camera::View::Overview);
    assert!(v.page.is_none() && v.back, "the room, with a way back");
    assert_eq!(v.hearts, "1,000 ♥", "only the number, as on the panel");
    tap(&mut app, KeyCode::Escape);
    frames(&mut app, 45);
    assert_eq!(page(&app).tabs.1, 0, "the panel again");
    run(&mut app, "workshop room");
    frames(&mut app, 50);
    use KeyCode::{ArrowLeft as L, ArrowRight as R, ArrowUp as U};
    for k in [R, R, R, R, L, L, L, L, L, L, L, U, R, R, R, R] {
        if scene(&app).room_sel == Some(ocw_ui::workshop::model::RoomItem::Bike(1)) {
            break;
        }
        tap(&mut app, k);
    }
    assert_eq!(view(&app).focus, Some(1));
    tap(&mut app, KeyCode::Enter);
    assert!(view(&app).swap.is_some(), "the swap plays");
    frames(&mut app, 80);
    let s = scene(&app);
    assert_eq!(s.stand, 1);
    assert_eq!(page(&app).tabs.1, 0, "its parts");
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

/// The tabs and the list with the keyboard: E / Q the tabs, ↓ and Enter a
/// row's page, Esc the list with the marker on that row.
#[test]
fn the_tabs_and_the_list_with_the_keyboard() {
    let mut app = app();
    run(&mut app, "workshop open");
    assert_eq!(page(&app).tabs.0, ["Bike", "Clothes", "Rider"]);
    for (key, tab) in [
        (KeyCode::KeyE, 1),
        (KeyCode::KeyE, 2),
        (KeyCode::KeyE, 0),
        (KeyCode::KeyQ, 2),
        (KeyCode::KeyQ, 1),
        (KeyCode::KeyQ, 0),
    ] {
        tap(&mut app, key);
        assert_eq!(page(&app).tabs.1, tab);
        assert_eq!(view(&app).rider.is_some(), tab > 0);
    }
    let wheels = row(&app, "Wheels & tyres");
    go_to(&mut app, KeyCode::ArrowDown, wheels);
    tap(&mut app, KeyCode::Enter);
    frames(&mut app, 45);
    assert_eq!(title(&app).as_deref(), Some("Wheels & tyres"));
    tap(&mut app, KeyCode::Escape);
    assert_eq!(title(&app), None, "the list");
    assert_eq!(view(&app).page_focus, Some((wheels, true)));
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

/// Fingers on the scene beside the panel: a tap on a wheel opens its page, a
/// drag turns the bike and opens nothing, two fingers go back a step; no
/// marker shows for them. *Room*, a tap on a bike of the wall, its ‹ Back.
#[test]
fn fingers_beside_the_panel_and_in_the_room() {
    let mut app = app();
    run(&mut app, "workshop open");
    frames(&mut app, 5);
    let tap_at = |app: &mut App, at: Vec2| {
        touch(app, TouchPhase::Started, 1, at);
        touch(app, TouchPhase::Ended, 1, at);
        frames(app, 45);
    };
    let two = |app: &mut App| {
        let at = [Vec2::new(900.0, 600.0), Vec2::new(1000.0, 600.0)];
        touch(app, TouchPhase::Started, 2, at[0]);
        touch(app, TouchPhase::Started, 3, at[1]);
        touch(app, TouchPhase::Ended, 2, at[0]);
        touch(app, TouchPhase::Ended, 3, at[1]);
        frames(app, 45);
    };
    let part = |app: &App, name: &str| {
        let v = view(app);
        let p = v.parts.iter().find(|p| p.label == name);
        p.and_then(|p| p.screen)
            .unwrap_or_else(|| panic!("{:?}", v.parts))
    };
    let wheels = part(&app, "Wheels");
    tap_at(&mut app, wheels);
    assert_eq!(title(&app).as_deref(), Some("Wheels & tyres"));
    assert!(!view(&app).page_focus.unwrap().1, "no ring for a finger");
    two(&mut app);
    assert_eq!(title(&app), None, "the list");
    // A fast drag over the bike.
    let turned = scene(&app).orbit.yaw;
    let y = 400.0;
    touch(&mut app, TouchPhase::Started, 1, Vec2::new(900.0, y));
    touch(&mut app, TouchPhase::Moved, 1, Vec2::new(700.0, y));
    touch(&mut app, TouchPhase::Moved, 1, Vec2::new(500.0, y));
    touch(&mut app, TouchPhase::Ended, 1, Vec2::new(480.0, y));
    let s = scene(&app);
    assert!((s.orbit.yaw - turned).abs() > 0.2, "turned");
    assert_eq!((s.stand, title(&app)), (0, None), "and nothing else");
    // The room: a bike of the wall onto the stand.
    press(&mut app, Target::Room);
    frames(&mut app, 50);
    let (item, at) = {
        let world = app.world();
        let layout = ocw_assets::workshop::layout(7);
        let pose = scene(&app).pose(&layout);
        let hook = layout.hooks[3].bike.0;
        let _ = world;
        (3, pose.to_screen(Vec2::new(1280.0, 720.0), hook).unwrap())
    };
    tap_at(&mut app, at);
    frames(&mut app, 60);
    assert_eq!(scene(&app).stand, item);
    press(&mut app, Target::Room);
    frames(&mut app, 50);
    assert!(view(&app).back);
    point(&mut app, &[WorkshopPointerEvent::Back]);
    assert_eq!(page(&app).tabs.1, 0, "‹ Back: the panel");
    two(&mut app);
    assert!(!view(&app).open, "back from the list leaves");
}

/// 4T (11.4.3 T4, through the app's input): while a finger is on the open
/// panel, its drag is the panel's – the bike behind it does not turn;
/// beside it the same drag turns it.
#[test]
fn a_drag_on_the_panel_is_not_the_scenes() {
    use ocw_render::workshop_page::PagePointer;
    let mut app = app();
    run(&mut app, "workshop open");
    let drag = |app: &mut App| {
        let y = 400.0;
        touch(app, TouchPhase::Started, 1, Vec2::new(900.0, y));
        touch(app, TouchPhase::Moved, 1, Vec2::new(700.0, y));
        touch(app, TouchPhase::Moved, 1, Vec2::new(500.0, y));
        touch(app, TouchPhase::Ended, 1, Vec2::new(480.0, y));
        frames(app, 30);
    };
    let before = scene(&app).orbit.yaw;
    app.insert_resource(PagePointer::owning());
    drag(&mut app);
    assert_eq!(scene(&app).orbit.yaw, before, "the panel's drag");
    app.world_mut().remove_resource::<PagePointer>();
    drag(&mut app);
    assert_ne!(scene(&app).orbit.yaw, before, "the scene's drag");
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
    let mark = |app: &App| view(app).page_focus.map(|f| f.0);
    // LB / RB the tabs, the D-pad the rows, A a row's page, B back.
    press(&mut app, GamepadButton::RightTrigger);
    assert_eq!(page(&app).tabs.1, 1, "Clothes");
    press(&mut app, GamepadButton::LeftTrigger);
    assert_eq!(page(&app).tabs.1, 0, "Bike");
    press(&mut app, GamepadButton::DPadDown);
    assert_eq!(mark(&app), Some(Target::Row(1)));
    press(&mut app, GamepadButton::South);
    frames(&mut app, 45);
    assert_eq!(title(&app).as_deref(), Some(&*page(&app).list[1].name));
    press(&mut app, GamepadButton::East);
    assert_eq!((title(&app), mark(&app)), (None, Some(Target::Row(1))));
    // Up to the tabs, right to *Room*, A.
    for _ in 0..2 {
        press(&mut app, GamepadButton::DPadUp);
    }
    for _ in 0..3 {
        press(&mut app, GamepadButton::DPadRight);
    }
    assert_eq!(mark(&app), Some(Target::Room));
    press(&mut app, GamepadButton::South);
    frames(&mut app, 50);
    assert_eq!(scene(&app).view(), camera::View::Overview);
    let own = RoomItem::Bike(scene(&app).stand);
    assert_eq!(scene(&app).room_sel, Some(own));
    press(&mut app, GamepadButton::DPadRight);
    assert_ne!(scene(&app).room_sel, Some(own), "moved");
    // The mirror: the clothes.
    choose(&mut app, RoomItem::Mirror);
    press(&mut app, GamepadButton::South);
    frames(&mut app, 50);
    assert_eq!(page(&app).tabs.1, 1);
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

/// The list of the clothes, the camera at the rider.
fn to_mirror(app: &mut App) {
    run(app, "workshop open");
    tap(app, KeyCode::KeyE);
    frames(app, 40);
    assert_eq!(page(app).tabs.1, 1, "Clothes");
    assert_eq!(scene(app).view(), camera::View::List(camera::Shot::Body));
}

/// What a press on the rider opens is where their bones are, also turned
/// (the user's iPhone, 2026-12-02: "when the torso is rotated, the blue
/// dots stay in their place").
#[test]
fn the_riders_parts_turn_with_the_rider() {
    let mut app = app();
    to_mirror(&mut app);
    // (The gloves: on the hand.)
    let rest = view(&app).parts[9].pos;
    run(&mut app, "workshop orbit 115");
    frames(&mut app, 2);
    let v = view(&app);
    let t = app.world().resource::<Time>().elapsed_secs();
    let layout = ocw_assets::workshop::layout(scene(&app).bikes.len());
    let rider = v.rider.as_ref().expect("the rider");
    let want =
        ocw_render::workshop::standing_rider_spots(&layout, &rider.look.character, rider.yaw, t);
    assert_eq!(v.parts.len(), want.len());
    for (p, w) in v.parts.iter().zip(want) {
        assert!(p.pos.distance(w) < 1e-3, "{} {} {}", p.label, p.pos, w);
    }
    assert!(v.parts[9].pos.distance(rest) > 0.05, "the hand turned");
}

/// The old room's names on the console, in scripts and in web links open
/// what is there now: the clothes for the mirror and the dressing room, *My
/// bikes* for the bench and the "+" hook, the bike for the stand.
#[test]
fn the_old_names_open_the_new_places() {
    let mut app = app();
    run(&mut app, "workshop open");
    for (line, tab, page_title) in [
        ("workshop mirror", 1, None),
        ("workshop station 3", 0, None),
        ("workshop dressing", 1, None),
        ("workshop bench", 0, Some("My bikes")),
        ("workshop station 5", 1, None),
        ("workshop plus", 0, Some("My bikes")),
        ("workshop station 4", 0, Some("My bikes")),
        ("workshop.dress torso", 1, Some("Jersey")),
    ] {
        run(&mut app, line);
        frames(&mut app, 45);
        let p = page(&app);
        assert_eq!((p.tabs.1, p.title.as_deref()), (tab, page_title), "{line}");
    }
    for line in ["workshop station 1", "workshop station 2", "workshop room"] {
        run(&mut app, "workshop back");
        run(&mut app, line);
        frames(&mut app, 45);
        assert_eq!(scene(&app).view(), camera::View::Overview, "{line}");
    }
    run(&mut app, "workshop.dress try-on");
    frames(&mut app, 45);
    assert_eq!(scene(&app).view(), camera::View::TryOn);
    run(&mut app, "workshop close");
    assert!(!view(&app).open);
}

/// The garage door's "Go Ride! 🚴🏻" (the user, 2026-12-05: 'Add a new
/// button on the garage door "Go Ride! 🚴🏻"'; spec 4C *Go Ride*): opened
/// from the menu, the list's *Go Ride!* and in the room the door's – its
/// click, the arrows with Enter and the pad's D-pad with A – each leave the
/// workshop into the ride – the menu stays closed,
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
    // The list's: pressed, and with the keys.
    open_from_menu(&mut app);
    frames(&mut app, 60);
    assert_eq!(view(&app).go_ride, None, "the door's is the room's");
    press(&mut app, Target::GoRide);
    frames(&mut app, 5);
    riding(&app);
    open_from_menu(&mut app);
    go_to(&mut app, KeyCode::ArrowDown, Target::GoRide);
    tap(&mut app, KeyCode::Enter);
    frames(&mut app, 5);
    riding(&app);
    // The door's click (the button's pointer event).
    let open_room = |app: &mut App| {
        open_from_menu(app);
        run(app, "workshop room");
    };
    open_room(&mut app);
    frames(&mut app, 60);
    assert_eq!(view(&app).go_ride, Some(false), "Go Ride! shown");
    app.world_mut()
        .resource_mut::<WorkshopPointer>()
        .0
        .push(WorkshopPointerEvent::GoRide);
    frames(&mut app, 5);
    riding(&app);
    // The keys: Up onto it (its focus frame), Enter.
    open_room(&mut app);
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
    open_room(&mut app);
    frames(&mut app, 60);
    let pad = app.world_mut().spawn(Gamepad::default()).id();
    let button = |app: &mut App, b: GamepadButton| {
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
        button(&mut app, GamepadButton::DPadUp);
    }
    assert!(scene(&app).go_ride_focus, "the D-pad reaches it");
    button(&mut app, GamepadButton::South);
    frames(&mut app, 5);
    riding(&app);
}

/// The clothes with the keyboard (spec 4C, 4T): the arrows over the list and
/// the page, and what the marker is on shows on the rider; the TT helmet one heart short, then tried on and bought with X
/// and no question, with an *Undo*; the glasses and a mirror lens put on at
/// once; *On the bike* and back; leaving sends the look and the kit.
#[test]
fn the_dressing_room_with_the_keyboard() {
    let mut app = app();
    to_mirror(&mut app);
    let v = view(&app);
    let rider = v.rider.clone().expect("the rider beside the list");
    assert!(!rider.on_stand && rider.kit.is_empty(), "the base kit");
    assert!(v.mirror, "the reflection");
    assert_eq!(v.parts.len(), 13, "a press on every category");
    // Down to the jersey, Enter: its page, the marker on the one that is
    // worn. Esc: the list, the marker on the row.
    let jersey = row(&app, "Jersey");
    go_to(&mut app, KeyCode::ArrowDown, jersey);
    tap(&mut app, KeyCode::Enter);
    assert_eq!(title(&app).as_deref(), Some("Jersey"));
    let on = card(&page(&app), "Club").map(|c| c.0);
    assert_eq!(view(&app).page_focus.map(|f| f.0), on);
    tap(&mut app, KeyCode::Escape);
    assert_eq!(view(&app).page_focus, Some((jersey, true)));
    // The TT helmet costs 500 ♥, the rider has 499.
    run(&mut app, &format!("hearts.grant {}", 499 - START));
    let helmet = row(&app, "Helmet & cap");
    go_to(&mut app, KeyCode::ArrowUp, helmet);
    tap(&mut app, KeyCode::Enter);
    frames(&mut app, 40);
    assert_eq!(title(&app).as_deref(), Some("Helmet & cap"));
    let mut tt = None;
    for _ in 0..24 {
        let at = view(&app).page_focus.unwrap().0;
        let c = card(&page(&app), "Time trial").filter(|c| c.0 == at);
        if c.is_some() {
            tt = c;
            break;
        }
        tap(&mut app, KeyCode::ArrowRight);
    }
    let (_, word, tone) =
        tt.unwrap_or_else(|| panic!("→ goes to the TT helmet: {:#?}", page(&app)));
    assert_eq!((word.as_str(), tone), ("500 ♥", Tone::Short));
    // The marker on it already shows it on the rider, nothing is bought.
    assert_eq!(view(&app).rider.unwrap().kit, ["helmet-tt"]);
    assert!(page(&app).buy.is_none());
    tap(&mut app, KeyCode::Enter);
    let b = the_box(&app);
    assert_eq!(b.name, "Time-trial helmet");
    assert_eq!(b.buttons[0].label, "1 ♥ short");
    assert!(b.compare.contains("faster on the flat"), "{b:?}");
    tap(&mut app, KeyCode::KeyX);
    assert_eq!(balance(&app), 499, "nothing bought");
    run(&mut app, "hearts.grant 1");
    assert_eq!(the_box(&app).buttons[0].label, "Buy and wear · 500 ♥");
    tap(&mut app, KeyCode::KeyX);
    frames(&mut app, 3);
    assert_eq!(balance(&app), 0);
    let worn = |app: &App, s: Slot| {
        let st = app.world().resource::<WorkshopState>();
        let g = st.wallet.get("Rider").unwrap();
        g.kit_on(cat(), s).unwrap().id.clone()
    };
    assert_eq!(worn(&app, Slot::Helmet), "helmet.tt.top");
    assert_eq!(the_box(&app).buttons[0].label, "Undo");
    // X again buys nothing and takes nothing back.
    tap(&mut app, KeyCode::KeyX);
    frames(&mut app, 3);
    assert_eq!(
        (balance(&app), worn(&app, Slot::Helmet)),
        (0, "helmet.tt.top".into())
    );
    // A free choice is on at once: round glasses.
    open_page(&mut app, "glasses");
    let (round, ..) = find(&mut app, "Round");
    press(&mut app, round);
    let riding = |app: &App| app.world().resource::<RiderProfiles>().riding.clone();
    assert_eq!(riding(&app).character().glasses, 2);
    // Down to the lens colours, → to the blue mirror lens (shown), Enter.
    let blue = ocw_core::character::lens_parse("mirror-blue").unwrap();
    let blue = card(&page(&app), &blue.to_string())
        .expect("the blue mirror lens")
        .0;
    let Target::Choice { group, at } = blue else {
        unreachable!()
    };
    for _ in 0..12 {
        let key = match view(&app).page_focus.unwrap().0 {
            Target::Choice { group: g, at: a } if g == group => match a.cmp(&at) {
                std::cmp::Ordering::Less => KeyCode::ArrowRight,
                std::cmp::Ordering::Equal => break,
                std::cmp::Ordering::Greater => KeyCode::ArrowLeft,
            },
            _ => KeyCode::ArrowDown,
        };
        tap(&mut app, key);
    }
    assert_eq!(view(&app).page_focus.map(|f| f.0), Some(blue));
    let shown = view(&app).rider.unwrap().look.character.lens;
    assert_eq!(
        shown,
        ocw_core::character::lens_parse("mirror-blue"),
        "live"
    );
    assert_eq!(riding(&app).lens, None);
    tap(&mut app, KeyCode::Enter);
    frames(&mut app, 3);
    assert_eq!(riding(&app).lens.as_deref(), Some("mirror-blue"), "kept");
    // *On the bike* and back to the list.
    run(&mut app, "workshop.page clothes");
    press(&mut app, Target::OnBike);
    frames(&mut app, 40);
    assert_eq!(scene(&app).view(), camera::View::TryOn);
    assert!(view(&app).rider.unwrap().on_stand);
    assert!(view(&app).page.is_none(), "nothing before the rider");
    tap(&mut app, KeyCode::Escape);
    frames(&mut app, 40);
    assert!(!view(&app).rider.unwrap().on_stand, "Back: standing again");
    assert_eq!(page(&app).tabs.1, 1);
    // Leaving applies: the server rides with the TT helmet (Open, free
    // ride) and has the character with the lens.
    leave(&mut app);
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
/// helmet's page has it free at 0 ♥, under the pointer it is on the rider
/// in the mirror, one press takes it without a heart and keeps it in the
/// wallet; leaving sends it with the kit – the server rides with it, the
/// other riders' view draws it, and the physics stays the plain helmet's.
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
    open_page(&mut app, "helmet");
    let (fedora, word, _) = find(&mut app, "Red fedora");
    assert_eq!(word, "free");
    hover(&mut app, Some(fedora));
    assert_eq!(
        view(&app).rider.unwrap().kit,
        ["helmet-red-fedora"],
        "shown"
    );
    press(&mut app, fedora);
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
    assert_eq!(view(&app).rider.unwrap().kit, ["helmet-red-fedora"], "worn");
    leave(&mut app);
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
/// the page has the free ones and the pairs that cost hearts – one heart
/// short, tried on the bare head, bought and worn; the frame takes its
/// colour; the server and the other riders get the pair; free glasses take
/// the pair off again without losing it.
#[test]
fn the_cycling_glasses_are_bought_and_worn() {
    use ocw_core::glasses::PAIRS;
    let mut app = app();
    let part = cat().get("glasses.shield-full.top").unwrap();
    run(
        &mut app,
        &format!("hearts.grant {}", i64::from(part.hearts) - 1 - START),
    );
    to_mirror(&mut app);
    open_page(&mut app, "glasses");
    let name = short("glasses.shield-full.top");
    let (shield, _, tone) = find(&mut app, &name);
    assert_eq!(tone, Tone::Short);
    press(&mut app, shield);
    assert_eq!(the_box(&app).buttons[0].label, "1 ♥ short");
    assert_eq!(
        view(&app).rider.unwrap().kit,
        [PAIRS[6].model, "helmet-off"],
        "on the bare head"
    );
    assert_eq!(the_box(&app).note, None, "a look: nothing about races");
    run(&mut app, "hearts.grant 1");
    press(&mut app, Target::Buy);
    frames(&mut app, 3);
    assert_eq!(balance(&app), 0, "paid");
    assert_eq!(find(&mut app, &name).2, Tone::On, "worn");
    run(&mut app, "character --glasses-frame #D8402A");
    leave(&mut app);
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

/// A part's name under its picture.
fn short(id: &str) -> String {
    cat().get(id).unwrap().short.clone().expect("a short name")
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

/// The same pages with the gamepad (LB / RB the tabs, the pad, A, B), the
/// mouse (a click on the rider's body, also while a page is open) and
/// touch (a tap on the body): the socks with their colour, the jerseys, the
/// newk.it kit, the eyes.
#[test]
fn the_dressing_room_with_gamepad_mouse_and_touch() {
    use bevy::input::gamepad::{Gamepad, GamepadButton};
    let mut app = app();
    to_mirror(&mut app);
    let pad = app.world_mut().spawn(Gamepad::default()).id();
    let button = |app: &mut App, b: GamepadButton| {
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
    // RB: the next tab, LB: back.
    button(&mut app, GamepadButton::RightTrigger);
    assert_eq!((page(&app).tabs.1, title(&app)), (2, None), "Rider");
    button(&mut app, GamepadButton::LeftTrigger);
    assert_eq!(page(&app).tabs.1, 1, "Clothes");
    // Down to *Go Ride!* and *On the bike* beside it, A.
    for _ in 0..20 {
        if view(&app).page_focus.map(|f| f.0) == Some(Target::OnBike) {
            break;
        }
        let at_feet = view(&app).page_focus.map(|f| f.0) == Some(Target::GoRide);
        button(
            &mut app,
            if at_feet {
                GamepadButton::DPadLeft
            } else {
                GamepadButton::DPadDown
            },
        );
    }
    assert_eq!(view(&app).page_focus.map(|f| f.0), Some(Target::OnBike));
    button(&mut app, GamepadButton::South);
    frames(&mut app, 40);
    assert_eq!(scene(&app).view(), camera::View::TryOn);
    assert!(view(&app).back, "a button for the way back");
    button(&mut app, GamepadButton::East);
    frames(&mut app, 60);
    assert_eq!(page(&app).tabs.1, 1, "the list again");
    let part = |app: &App, name: &str| {
        let v = view(app);
        let p = v.parts.iter().find(|p| p.label == name);
        p.and_then(|p| p.screen)
            .unwrap_or_else(|| panic!("{:?}", v.parts))
    };
    // Touch: a tap on the socks opens the socks with their colours;
    // a press on a square is the socks' colour, kept in the rider.
    let feet = part(&app, "Socks");
    touch(&mut app, TouchPhase::Started, 7, feet);
    touch(&mut app, TouchPhase::Ended, 7, feet);
    // (Longer than a double tap: `press` reports no place of its own.)
    frames(&mut app, 25);
    assert_eq!(title(&app).as_deref(), Some("Socks"));
    let colour = ocw_core::bike::PALETTE[3];
    let (square, ..) = find(&mut app, &colour.to_string());
    press(&mut app, square);
    let look = |app: &App| app.world().resource::<RiderProfiles>().riding.look();
    assert_eq!(look(&app).design.socks, Some(colour));
    // The mouse: back to the whole rider, a click on the chest.
    tap(&mut app, KeyCode::Escape);
    frames(&mut app, 40);
    let torso = part(&app, "Jersey");
    app.world_mut()
        .resource_mut::<WorkshopState>()
        .queued
        .push(Act::Activate(torso + Vec2::new(4.0, 6.0)));
    frames(&mut app, 25);
    assert_eq!(title(&app).as_deref(), Some("Jersey"));
    // The newk.it kit applied (with the rider's name on it, its colours).
    let (newkit, ..) = find(&mut app, "newk.it");
    press(&mut app, newkit);
    assert_eq!(look(&app).pattern, ocw_core::KitPattern::Newkit);
    // The Rider tab by a click; its eyes.
    press(&mut app, Target::Tab(2));
    frames(&mut app, 25);
    let eyes = (page(&app).list.iter())
        .position(|r| r.name.starts_with("Eyes"))
        .unwrap();
    press(&mut app, Target::Row(eyes));
    frames(&mut app, 45);
    assert_eq!(title(&app), Some(page(&app).list[eyes].name.clone()));
}

/// Spec 4R, P1 (the user, 2026-12-13): a bike or body choice is only
/// chosen by a press. The beards of the Rider tab, through the
/// real input: the keyboard's arrows, the pointer's hover and its leaving,
/// the gamepad's pad and A, the mouse click – a focus or a hover shows the
/// preview on the rider and saves nothing, leaving
/// the picture puts the saved beard back, Enter / A / a click choose it.
#[test]
fn a_beard_is_chosen_only_by_a_press_with_every_device() {
    use bevy::input::gamepad::{Gamepad, GamepadButton};
    let mut app = app();
    to_mirror(&mut app);
    let pad = app.world_mut().spawn(Gamepad::default()).id();
    let button = |app: &mut App, b: GamepadButton| {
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
    open_page(&mut app, "beard");
    let beard_now = |app: &App| {
        app.world()
            .resource::<RiderProfiles>()
            .riding
            .character()
            .beard
    };
    let shown = |app: &App| view(app).rider.expect("the rider").look.character.beard;
    let saved = beard_now(&app);
    let at = |b: u8| match view(&app).page_focus.unwrap().0 {
        Target::Choice { group, .. } => Target::Choice {
            group,
            at: b.into(),
        },
        t => panic!("{t:?}"),
    };
    // (Its own page: the beards, then the moustaches and the colour.)
    let Target::Choice { group, .. } = at(0) else {
        unreachable!()
    };
    let beard = |b: usize| Target::Choice { group, at: b };
    let marked = |app: &App| match view(app).page_focus {
        Some((Target::Choice { at, .. }, _)) => at,
        f => panic!("{f:?}"),
    };
    let home = marked(&app);
    assert_eq!(home, saved as usize, "the marker starts on what is on");
    // Keyboard: → previews the next beard on the rider, saves nothing.
    tap(&mut app, KeyCode::ArrowRight);
    assert_eq!(marked(&app), home + 1);
    assert_eq!(shown(&app) as usize, home + 1, "the rider shows it");
    assert_eq!(beard_now(&app), saved, "nothing saved by a focus");
    // The pointer: over another picture, then away – the saved one is back.
    let other = home + 3;
    hover(&mut app, Some(beard(other)));
    assert_eq!(shown(&app) as usize, other, "hover previews");
    assert_eq!(beard_now(&app), saved, "nothing saved by a hover");
    hover(&mut app, None);
    assert_eq!(
        shown(&app) as usize,
        other,
        "not yet: the gap between pictures"
    );
    frames(&mut app, 12);
    assert_eq!(shown(&app), saved, "leaving puts the saved choice back");
    assert_eq!(beard_now(&app), saved);
    // A click chooses.
    press(&mut app, beard(other));
    assert_eq!(beard_now(&app) as usize, other, "the click chose it");
    // The gamepad: the pad's left previews, A chooses.
    button(&mut app, GamepadButton::DPadLeft);
    assert_eq!(marked(&app), other - 1);
    assert_eq!(beard_now(&app) as usize, other, "the pad only previews");
    assert_eq!(shown(&app) as usize, other - 1);
    button(&mut app, GamepadButton::South);
    frames(&mut app, 3);
    assert_eq!(beard_now(&app) as usize, other - 1, "A chose it");
    // The keyboard: → and Enter.
    tap(&mut app, KeyCode::ArrowRight);
    assert_eq!(beard_now(&app) as usize, other - 1);
    tap(&mut app, KeyCode::Enter);
    frames(&mut app, 3);
    assert_eq!(beard_now(&app) as usize, other, "Enter chose it");
    // Back with a preview: the saved beard shows again.
    tap(&mut app, KeyCode::ArrowLeft);
    assert_ne!(shown(&app) as usize, other);
    tap(&mut app, KeyCode::Escape);
    frames(&mut app, 3);
    assert_eq!(shown(&app) as usize, other, "Back restores");
    assert_eq!(beard_now(&app) as usize, other);
}

/// What the panel's observers push (a click, a tap), as they do.
fn point(app: &mut App, events: &[WorkshopPointerEvent]) {
    app.world_mut()
        .resource_mut::<WorkshopPointer>()
        .0
        .extend_from_slice(events);
    frames(app, 3);
}

/// The jersey's page opened; its race number.
fn open_number(app: &mut App) -> Target {
    to_mirror(app);
    run(app, "workshop.dress torso jersey-designer");
    frames(app, 45);
    assert_eq!(title(app).as_deref(), Some("Jersey"));
    value(app, "Race number").0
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
/// field could be changed at all. Now − and + step it, a press on it opens
/// on-screen keys.
#[test]
fn the_race_number_is_changed_with_the_pointer_alone() {
    use WorkshopPointerEvent as E;
    use ocw_render::workshop::NumberKey as K;
    let mut app = app();
    let n = open_number(&mut app);
    let Target::Value(group) = n else {
        unreachable!()
    };
    // A press on the value opens the keys; 4 2 shows, OK keeps it.
    press(&mut app, n);
    assert!(the_box(&app).keys);
    point(&mut app, &[E::Page(Target::Key(K::Digit(4)))]);
    // The pointer's way to the next key: over the gap.
    hover(&mut app, None);
    frames(&mut app, 15);
    press(&mut app, Target::Key(K::Digit(2)));
    frames(&mut app, 100);
    assert_eq!((shown_number(&app), number(&app)), (42, 0), "until OK");
    press(&mut app, Target::Key(K::Ok));
    assert_eq!((shown_number(&app), number(&app)), (42, 42), "kept");
    assert!(page(&app).buy.is_none(), "the keys are gone");
    // + twice, the pointer elsewhere: kept once it rests.
    press(&mut app, Target::Step { group, by: 1 });
    press(&mut app, Target::Step { group, by: 1 });
    hover(&mut app, Some(Target::More));
    assert_eq!((shown_number(&app), number(&app)), (44, 42));
    frames(&mut app, 40);
    assert_eq!((shown_number(&app), number(&app)), (44, 44));
    // Back with the keys open: only they close, the number stays.
    press(&mut app, n);
    press(&mut app, Target::Key(K::Digit(7)));
    press(&mut app, Target::Back);
    assert_eq!(title(&app).as_deref(), Some("Jersey"));
    assert!(page(&app).buy.is_none());
    assert_eq!((shown_number(&app), number(&app)), (44, 44));
    // The server has it, so every other rider sees it.
    assert_eq!(number_on_the_server(&mut app), Some(44));
    // None again (an Esc too many had opened the ride's menu, which takes
    // the input).
    run(&mut app, "menu close");
    run(&mut app, "workshop.dress torso jersey-designer");
    frames(&mut app, 60);
    assert_eq!(value(&app, "Race number").1, "44");
    for t in [n, Target::Key(K::None), Target::Key(K::Ok)] {
        press(&mut app, t);
    }
    assert_eq!((shown_number(&app), number(&app)), (0, 0));
    assert!(matches!(number_on_the_server(&mut app), None | Some(0)));
}

/// The race number typed on the keyboard: digits, Backspace (which goes
/// back everywhere else), Delete for none; a fourth digit is ignored; Esc
/// leaves without a change.
#[test]
fn the_race_number_is_typed_on_the_keyboard() {
    let mut app = app();
    let n = open_number(&mut app);
    assert!(view(&app).page_focus.is_some());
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
    assert_eq!(view(&app).page_focus, Some((n, true)), "on the number");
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
    tap(&mut app, KeyCode::Backspace);
    assert_eq!(title(&app), None, "the list");
}

/// The race number with the gamepad: the D-pad steps by one, held it runs
/// – by one, then by tens – and stops at none; A chooses.
#[test]
fn the_race_number_is_run_through_with_the_gamepad() {
    use bevy::input::gamepad::{Gamepad, GamepadButton as B};
    let mut app = app();
    let n = open_number(&mut app);
    press(&mut app, n);
    press(&mut app, Target::Back);
    assert_eq!(view(&app).page_focus, Some((n, true)));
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
    to_mirror(&mut app);
    assert!(!view(&app).mirror);
}

/// The bench (spec 4D) in the app: `workshop plus` opens *My bikes* with
/// the new ones; `bikes.buy` hangs the new bike there – the scene and the
/// view get a hook more –, `bikes.sell` frees it again.
#[test]
fn bikes_are_bought_onto_the_plus_hook_and_sold() {
    let mut app = app();
    run(&mut app, "hearts.grant 10000");
    run(&mut app, "workshop open");
    run(&mut app, "workshop plus");
    frames(&mut app, 30);
    let v = view(&app);
    let p = v.page.expect("the panel");
    assert_eq!(p.title.as_deref(), Some("My bikes"));
    assert!(card(&p, "Road").is_some(), "{:#?}", p.targets());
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

/// "Frame & paint" → "frame-paint" (a page's console name).
fn slug(name: &str) -> String {
    let words = name.split(|c: char| !c.is_alphanumeric());
    let words: Vec<_> = words.filter(|w| !w.is_empty()).collect();
    words.join("-").to_lowercase()
}

/// The rider's garage.
fn garage(app: &App) -> ocw_ui::workshop::wallet::Garage {
    let st = app.world().resource::<WorkshopState>();
    st.wallet.get("Rider").unwrap().clone()
}

/// The ids fitted on the road bike, by slot.
fn fitted(app: &App) -> Vec<(Slot, String)> {
    let g = garage(app);
    let b = g.bike("road").unwrap();
    Slot::ALL
        .into_iter()
        .filter_map(|s| Some((s, g.part_on(cat(), b, s)?.id.clone())))
        .collect()
}

/// The wheels' page in the app (4T) with every device: each picture is of
/// the part on this bike; the keyboard, the gamepad and the mouse show what
/// they are on, on the stand; a tap tries it on, a tap on the fitted ones
/// takes it off; leaving the page with something tried on says that nothing
/// was bought.
#[test]
fn the_wheels_page_with_every_device() {
    use bevy::input::gamepad::{Gamepad, GamepadButton};
    let mut app = app();
    run(&mut app, "workshop open");
    let wheels = row(&app, "Wheels & tyres");
    go_to(&mut app, KeyCode::ArrowDown, wheels);
    let bare = stand_variants(&app);
    tap(&mut app, KeyCode::Enter);
    frames(&mut app, 45);
    assert_eq!(title(&app).as_deref(), Some("Wheels & tyres"));
    let cards: Vec<_> = page(&app)
        .blocks
        .into_iter()
        .filter_map(|b| match b {
            BlockView::Pictures { cards, group, .. } => Some((group, cards)),
            _ => None,
        })
        .flat_map(|(g, c)| c.into_iter().map(move |c| (g, c)))
        .collect();
    let group = cards[0].0;
    for (_, c) in cards.iter().filter(|c| c.0 == group) {
        let ocw_render::thumbs::ThumbKey::Part(k) = &c.thumb else {
            panic!("a part's picture: {c:?}");
        };
        assert_eq!((k.profile, k.slot.as_str()), (ProfileId::Road, "wheels"));
    }
    let on = Target::Choice { group, at: 0 };
    assert_eq!(cards[0].1.tone, Tone::On);
    assert_eq!(view(&app).page_focus, Some((on, true)));
    // Keyboard and gamepad: the next one on the stand, nothing in the box.
    tap(&mut app, KeyCode::ArrowRight);
    let one = stand_variants(&app);
    assert_ne!(one, bare);
    let pad = app.world_mut().spawn(Gamepad::default()).id();
    app.world_mut()
        .get_mut::<Gamepad>(pad)
        .unwrap()
        .digital_mut()
        .press(GamepadButton::DPadRight);
    app.update();
    {
        let mut g = app.world_mut().get_mut::<Gamepad>(pad).unwrap();
        g.digital_mut().release(GamepadButton::DPadRight);
        g.digital_mut().clear();
    }
    app.update();
    assert_ne!(stand_variants(&app), one);
    assert!(page(&app).buy.is_none());
    // Mouse: over it, away from it.
    hover(&mut app, Some(Target::Choice { group, at: 1 }));
    assert_eq!(stand_variants(&app), one);
    hover(&mut app, None);
    frames(&mut app, 12);
    assert_eq!(stand_variants(&app), bare);
    // A tap tries it on and says what it is; the pointer goes, it stays.
    press(&mut app, Target::Choice { group, at: 1 });
    hover(&mut app, None);
    frames(&mut app, 12);
    assert_eq!(stand_variants(&app), one);
    let b = the_box(&app);
    assert!(b.buttons[0].label.starts_with("Buy and fit · "), "{b:?}");
    assert!(b.compare.contains(" g "), "{b:?}");
    // The fitted ones again: taken off, no box.
    press(&mut app, on);
    assert_eq!(stand_variants(&app), bare);
    assert!(page(&app).buy.is_none());
    // Tried on and left: nothing was bought, and it says so.
    press(&mut app, Target::Choice { group, at: 1 });
    let before = balance(&app);
    tap(&mut app, KeyCode::Escape);
    frames(&mut app, 3);
    assert_eq!(page(&app).above, ["Not bought"]);
    assert_eq!(stand_variants(&app), bare);
    assert_eq!(balance(&app), before);
}

/// 4T: a gear set brings its crank, cassette and chain; one press buys it
/// without a question, *Undo* puts everything back as it was – the old
/// gear set, its crank and all the hearts –, and it is offered only until
/// the page is left.
#[test]
fn a_gear_set_is_bought_and_undone() {
    let mut app = app();
    run(&mut app, "hearts.grant 20000");
    run(&mut app, "workshop open");
    // One is on already, with a crank of its own.
    run(&mut app, "workshop.buy groupset.road-mech.mid");
    open_page(&mut app, "gears");
    assert_eq!(title(&app).as_deref(), Some("Gears"));
    let (before, had) = (fitted(&app), balance(&app));
    let drawn = stand_variants(&app);
    let set = cat().get("groupset.road-electronic.top").unwrap();
    run(
        &mut app,
        &format!("workshop.page gears --choose {}", set.id),
    );
    frames(&mut app, 45);
    let b = the_box(&app);
    assert_eq!(b.name, set.name);
    press(&mut app, Target::Buy);
    frames(&mut app, 3);
    assert_eq!(balance(&app), had - i64::from(set.hearts));
    let now = fitted(&app);
    assert!(now.contains(&(Slot::Groupset, set.id.clone())));
    for id in &set.includes {
        assert!(now.iter().any(|(_, x)| x == id), "{id} came with it");
    }
    let b = the_box(&app);
    assert!(b.name.contains("fitted"), "{b:?}");
    assert_eq!(b.buttons[0].label, "Undo");
    frames(&mut app, 20);
    press(&mut app, Target::Undo);
    frames(&mut app, 3);
    assert_eq!(fitted(&app), before, "all four parts as before");
    assert_eq!(stand_variants(&app), drawn, "and on the stand");
    assert_eq!(balance(&app), had);
    assert!(garage(&app).items.iter().all(|i| i.part != set.id));
    let left = page(&app).buy.map(|b| b.buttons).unwrap_or_default();
    assert!(left.iter().all(|b| b.target != Target::Undo), "once");
    // Bought again, the page left and opened again: no Undo any more.
    run(
        &mut app,
        &format!("workshop.page gears --choose {}", set.id),
    );
    frames(&mut app, 45);
    press(&mut app, Target::Buy);
    frames(&mut app, 3);
    assert_eq!(the_box(&app).buttons[0].label, "Undo");
    tap(&mut app, KeyCode::Escape);
    open_page(&mut app, "gears");
    assert!(page(&app).buy.is_none());
    assert_eq!(balance(&app), had - i64::from(set.hearts));
}

/// 4T: a part that is on another bike says so, stays there on a press and
/// moves only with *Move it here*; the bike that gave it up has its basic
/// part again.
#[test]
fn a_part_of_another_bike_is_moved_by_its_button_only() {
    let mut app = app();
    run(&mut app, "hearts.grant 5000");
    run(
        &mut app,
        "workshop.buy tyres.road.performance --bike road-aero",
    );
    run(&mut app, "workshop open");
    open_page(&mut app, "tyres");
    let on = |app: &App, bike: &str| {
        let g = garage(app);
        g.equipped(bike, Slot::Tyres).map(|i| i.part.clone())
    };
    let (t, word, _) = find(&mut app, &short("tyres.road.performance"));
    assert_eq!(word, "other bike");
    press(&mut app, t);
    frames(&mut app, 5);
    assert_eq!(on(&app, "road"), None, "a press moves nothing");
    let b = the_box(&app);
    let place = b.place.expect("which bike");
    assert!(place.starts_with("Now on: "), "{place}");
    assert_eq!(b.buttons[0].label, "Move it here");
    let had = balance(&app);
    press(&mut app, Target::Buy);
    frames(&mut app, 3);
    assert_eq!(on(&app, "road").as_deref(), Some("tyres.road.performance"));
    assert_eq!(on(&app, "road-aero"), None);
    assert_eq!(balance(&app), had, "it is the rider's already");
    // The basic ones back: the moved part stays the rider's, and can be
    // sold – after a question whose marked answer keeps it.
    tap(&mut app, KeyCode::KeyX);
    assert_eq!(balance(&app), had);
    press(&mut app, t);
    press(&mut app, Target::Sell);
    assert_eq!(view(&app).page_focus.map(|f| f.0), Some(Target::No));
    tap(&mut app, KeyCode::Enter);
    frames(&mut app, 3);
    assert_eq!(on(&app, "road").as_deref(), Some("tyres.road.performance"));
    press(&mut app, t);
    press(&mut app, Target::Sell);
    frames(&mut app, 20);
    press(&mut app, Target::Yes);
    frames(&mut app, 3);
    assert_eq!(on(&app, "road"), None);
    assert!(balance(&app) > had);
}

/// 4T: twice quickly on *Buy* pays once, and the *Undo* that takes the
/// button's place does not take the second click: a double click is one
/// decision.
#[test]
fn a_double_press_on_buy_pays_once() {
    let mut app = app();
    run(&mut app, "hearts.grant 5000");
    run(&mut app, "workshop open");
    run(
        &mut app,
        "workshop.page tyres --choose tyres.road.performance",
    );
    frames(&mut app, 45);
    let (had, price) = (balance(&app), 164);
    assert_eq!(the_box(&app).buttons[0].label, "Buy and fit · 164 ♥");
    use WorkshopPointerEvent::Page;
    point(&mut app, &[Page(Target::Buy), Page(Target::Buy)]);
    assert_eq!(the_box(&app).buttons[0].label, "Undo");
    point(&mut app, &[Page(Target::Undo)]);
    frames(&mut app, 5);
    assert_eq!(balance(&app), had - price);
    assert_eq!(
        garage(&app)
            .items
            .iter()
            .filter(|i| i.part == "tyres.road.performance")
            .count(),
        1
    );
}

/// 4T: damage is repaired on the page of the part, at its price.
#[test]
fn a_damaged_wheel_is_repaired_on_its_page() {
    let mut app = app();
    run(&mut app, "hearts.grant 5000");
    run(&mut app, "workshop.damage front_wheel 40");
    run(&mut app, "workshop open");
    open_page(&mut app, "wheels");
    let row = page(&app)
        .list
        .into_iter()
        .find(|r| r.name == "Wheels & tyres");
    assert!(row.unwrap().damaged);
    let b = page(&app).blocks.into_iter().find_map(|b| match b {
        BlockView::Buttons(b) => b.into_iter().next(),
        _ => None,
    });
    let had = balance(&app);
    press(&mut app, b.expect("a repair").target);
    frames(&mut app, 3);
    assert!(balance(&app) < had);
    let g = garage(&app);
    assert!(g.bike("road").unwrap().damaged().is_empty());
    assert!(
        the_box(&app).name.starts_with("Repaired"),
        "{:?}",
        the_box(&app)
    );
}

/// The repairs of the open page: their buttons.
fn repairs(app: &App) -> Vec<(Target, String)> {
    let all = page(app).blocks.into_iter().filter_map(|b| match b {
        BlockView::Buttons(b) => Some(b),
        _ => None,
    });
    all.flatten().map(|b| (b.target, b.label)).collect()
}

/// 4T: both wheels damaged: a double click on the first repair repairs and
/// pays that wheel only, though the other button moves into its place; the
/// other one keeps its own name, also for Enter pressed again.
#[test]
fn a_double_press_on_a_repair_repairs_one_wheel() {
    use WorkshopPointerEvent::Page;
    let mut app = app();
    run(&mut app, "hearts.grant 5000");
    run(&mut app, "workshop.damage front_wheel 40");
    run(&mut app, "workshop.damage rear_wheel 40");
    run(&mut app, "workshop open");
    open_page(&mut app, "wheels");
    let both = repairs(&app);
    assert_eq!(both.len(), 2, "{both:?}");
    assert!(both[0].1.starts_with("Repair the front wheel · "));
    let had = balance(&app);
    point(&mut app, &[Page(both[0].0)]);
    frames(&mut app, 3);
    let left = repairs(&app);
    assert_eq!(left, [both[1].clone()], "its own name, as before");
    let once = balance(&app);
    assert!(once < had);
    // The second click lands on what is there now.
    point(&mut app, &[Page(left[0].0)]);
    frames(&mut app, 3);
    assert_eq!(balance(&app), once, "one decision");
    // Enter again: the marker is on a button that has gone.
    tap(&mut app, KeyCode::Enter);
    assert_eq!((balance(&app), repairs(&app).len()), (once, 1));
    // On purpose it is repaired.
    frames(&mut app, 25);
    point(&mut app, &[Page(left[0].0)]);
    frames(&mut app, 3);
    assert!(balance(&app) < once);
    assert!(repairs(&app).is_empty());
}

/// 4T: *Undo* goes when something else is put on, and never gives a ridden
/// part's whole price back – also not by the console.
#[test]
fn undo_ends_with_the_next_change_and_the_first_ride() {
    let mut app = app();
    run(&mut app, "hearts.grant 9000");
    run(&mut app, "workshop.buy wheels.road-alloy.mid");
    run(&mut app, "workshop open");
    let aero = (cat().parts.iter())
        .find(|p| {
            p.slot == Slot::Wheels
                && p.hearts > 0
                && p.id != "wheels.road-alloy.mid"
                && p.fits.contains(&ocw_core::BikeType::Road)
        })
        .unwrap();
    run(
        &mut app,
        &format!("workshop.page wheels --choose {}", aero.id),
    );
    frames(&mut app, 45);
    press(&mut app, Target::Buy);
    frames(&mut app, 3);
    assert_eq!(the_box(&app).buttons[0].target, Target::Undo);
    let had = balance(&app);
    // The basic ones on: they stay on.
    let (basic, ..) = find(&mut app, &short("wheels.road.base"));
    press(&mut app, basic);
    frames(&mut app, 3);
    let undo = |app: &App| {
        let b = page(app).buy.map(|b| b.buttons).unwrap_or_default();
        b.iter().any(|b| b.target == Target::Undo)
    };
    assert!(!undo(&app), "{:?}", page(&app).buy);
    run(&mut app, "workshop.undo");
    let on = |app: &App| garage(app).equipped("road", Slot::Wheels).map(|i| i.id);
    assert_eq!((on(&app), balance(&app)), (None, had));
    // Bought outside the workshop, ridden, then undone: no.
    leave(&mut app);
    run(&mut app, "menu close");
    run(&mut app, "workshop.buy tyres.road.performance");
    let had = balance(&app);
    {
        let mut s = app.world_mut().resource_mut::<WorkshopState>();
        assert!(s.wallet.ride("Rider", 50_000.0));
    }
    run(&mut app, "workshop.undo");
    assert_eq!(balance(&app), had, "sold for half, not undone");
}

/// What a rider had before the new pages is there with them, unchanged: a
/// wallet written before is loaded, every page of every tab is opened and
/// gone over with the marker, the workshop is left, and bikes, parts,
/// clothes, colours, paint, hearts and the look are the same.
#[test]
fn looking_at_every_page_changes_nothing() {
    use ocw_ui::workshop::order::{Answers, Tab};
    let mut app = app();
    for l in [
        "hearts.grant 20000",
        "workshop.buy groupset.road-mech.mid",
        "workshop.buy wheels.road-alloy.mid --bike gravel",
        "workshop.buy wheels.road-alloy.mid",
        "workshop.buy helmet.aero.upper",
        "workshop.buy glasses.retro.mid",
        "workshop.paint #43A047 --bike gravel",
        "bikes.buy frame.road.upper",
        "kit.design --jersey #1565C0 --pattern stripes --number 42 --socks #E53935",
        "character --hair 4 --beard full --glasses-frame #D8402A",
    ] {
        run(&mut app, l);
    }
    let all = |app: &App| {
        (
            garage(app),
            balance(app),
            app.world().resource::<RiderProfiles>().riding.look(),
        )
    };
    let before = all(&app);
    run(&mut app, "workshop open");
    for r in Tab::ALL
        .into_iter()
        .flat_map(|t| t.rows(Answers::default()))
        .filter(|r| **r != ocw_ui::workshop::order::RowId::Profile)
    {
        run(
            &mut app,
            &format!("workshop.page {} --more", slug(r.name())),
        );
        frames(&mut app, 5);
        for k in [KeyCode::ArrowDown; 6]
            .into_iter()
            .chain([KeyCode::ArrowUp])
        {
            // (On a value the arrows left and right would change it.)
            tap(&mut app, k);
        }
    }
    leave(&mut app);
    let after = all(&app);
    assert_eq!(after.0.items.len(), before.0.items.len());
    assert_eq!(
        format!("{:?}", after.0.bikes),
        format!("{:?}", before.0.bikes)
    );
    assert_eq!(after.0.kit, before.0.kit);
    assert_eq!((after.1, after.2), (before.1, before.2));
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
        whose_hearts(s)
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
    assert_eq!(label(&app), "account");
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
    // The pages (4T): a purchase with an account cannot be taken back with
    // today's requests, so it asks first and offers no Undo; a frame on the
    // shelf cannot be hung either.
    {
        run(&mut app, "workshop open");
        open_page(&mut app, "socks");
        let (shop, ..) = (page(&app).blocks.iter())
            .find_map(|b| match b {
                BlockView::Pictures { group, cards, .. } => {
                    cards.iter().find(|c| c.tone == Tone::Price).map(|c| {
                        (
                            Target::Choice {
                                group: *group,
                                at: c.at,
                            },
                            c.name.clone(),
                        )
                    })
                }
                _ => None,
            })
            .expect("one the rider can afford");
        let before = balance(&app);
        press(&mut app, shop);
        press(&mut app, Target::Buy);
        let b = the_box(&app);
        assert!(b.name.starts_with("Buy "), "asked first: {b:?}");
        assert_eq!(balance(&app), before);
        press(&mut app, Target::No);
        frames(&mut app, 5);
        assert_eq!(balance(&app), before);
        // Bought (4T): the box waits for the answer; pressing on and on –
        // also in the frames before the line is out – pays once.
        use WorkshopPointerEvent::Page;
        let price = {
            press(&mut app, shop);
            press(&mut app, Target::Buy);
            frames(&mut app, 25);
            let again = [Target::Yes, Target::Buy, Target::Yes].map(Page);
            // (Frame by frame from here: the answer is quick.)
            app.world_mut()
                .resource_mut::<WorkshopPointer>()
                .0
                .extend(again);
            app.update();
            let mut waited = false;
            for frame in 0..1200 {
                // (Every frame: the answer may be there in the next one,
                // before the box is drawn with it – `pages_tests` has what
                // the box says while the purchase waits.)
                waited |= app.world().resource::<WorkshopState>().waiting();
                if let Some(b) = page(&app).buy {
                    waited |= b.buttons.iter().any(|b| {
                        b.label == ocw_ui::workshop::order::WAITING && b.look == Look::Off
                    });
                }
                if balance(&app) != before {
                    break;
                }
                let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
                if frame % 2 == 0 {
                    keys.press(KeyCode::Enter);
                } else {
                    keys.release(KeyCode::Enter);
                }
                app.update();
                app.world_mut()
                    .resource_mut::<ButtonInput<KeyCode>>()
                    .clear();
                std::thread::sleep(Duration::from_millis(3));
            }
            app.world_mut()
                .resource_mut::<ButtonInput<KeyCode>>()
                .reset_all();
            assert!(waited, "the purchase waits for its answer");
            before - balance(&app)
        };
        let settled = |a: &App| !a.world().resource::<WorkshopState>().waiting();
        wait(&mut app, "all answers", &settled);
        let socks = |app: &App| {
            let g = garage(app);
            let mine = g.items.iter().filter(|i| i.part.starts_with("socks."));
            mine.count()
        };
        assert_eq!(socks(&app), 1, "one pair");
        assert_eq!(balance(&app), before - price);
        assert!(price > 0);
        // Sent twice by the console: once.
        app.world_mut()
            .resource_mut::<ConsoleState>()
            .queue("workshop.sell 3");
        run(&mut app, "workshop.sell 3");
        assert!(logged(&app, "not sent a second time"));
        wait(&mut app, "the sale", &settled);
        assert_eq!((socks(&app), balance(&app)), (0, before));
        // Refused: another device has spent the hearts meanwhile. The page
        // says so, with the part still on and the button under it.
        open_page(&mut app, "shoes");
        app.world_mut()
            .resource_mut::<WorkshopState>()
            .wallet
            .account
            .as_mut()
            .unwrap()
            .hearts = 50_000;
        let dear = (cat().parts.iter())
            .filter(|p| p.slot == Slot::Shoes)
            .max_by_key(|p| p.hearts)
            .unwrap();
        assert!(i64::from(dear.hearts) > before);
        let (shoes, ..) = find(&mut app, &short(&dear.id));
        press(&mut app, shoes);
        press(&mut app, Target::Buy);
        frames(&mut app, 25);
        press(&mut app, Target::Yes);
        wait(&mut app, "the refusal on the page", &|a| {
            page(a).buy.is_some_and(|b| b.refused.is_some())
        });
        let b = the_box(&app);
        assert!(b.refused.unwrap().contains("more needed"));
        assert_eq!(b.name, dear.name);
        assert_eq!(b.buttons[0].target, Target::Buy);
        // It goes with what it is about.
        let (other, _, tone) = find(&mut app, "");
        press(&mut app, other);
        assert!(tone != Tone::On || page(&app).buy.is_none());
        let still = page(&app).buy.and_then(|b| b.refused);
        assert_eq!(still, None);
        app.world_mut()
            .resource_mut::<WorkshopState>()
            .wallet
            .account
            .as_mut()
            .unwrap()
            .hearts = before;
        // A frame is a bike with an account: sold as a new one only.
        open_page(&mut app, "frame");
        let titles: Vec<String> = (page(&app).blocks.iter())
            .filter_map(|b| match b {
                BlockView::Pictures { title, .. } | BlockView::Colours { title, .. } => {
                    Some(title.clone())
                }
                _ => None,
            })
            .collect();
        assert_eq!(titles, ["Paint"]);
        // Offline everything can be looked at, nothing bought.
        open_page(&mut app, "socks");
        press(&mut app, shop);
        let online = |app: &mut App, on: bool| {
            let mut s = app.world_mut().resource_mut::<WorkshopState>();
            s.wallet.account.as_mut().unwrap().online = on;
        };
        online(&mut app, false);
        frames(&mut app, 2);
        assert_eq!(the_box(&app).buttons[0].label, "Offline: look only");
        press(&mut app, Target::Buy);
        assert_eq!(balance(&app), before);
        online(&mut app, true);
        leave(&mut app);
        run(&mut app, "menu close");
    }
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

/// The small lines of the open page.
fn lines(app: &App) -> Vec<String> {
    let all = page(app).blocks.into_iter().filter_map(|b| match b {
        BlockView::Lines(l) => Some(l),
        _ => None,
    });
    all.flatten().collect()
}

/// An app signed in at `dev`, its folder `dir`.
fn signed_in_app(dev: &ocw_test_issuer::TestIssuer, dir: &std::path::Path) -> App {
    let mut app = app();
    app.init_resource::<ocw_ui::menu::AccountMenu>()
        .add_plugins(crate::account::AccountPlugin {
            issuer: Some(dev.issuer.clone()),
            file: Some(dir.join("account.json")),
            open_url: Some(|url| {
                let url = url.to_owned();
                std::thread::spawn(move || {
                    let _ = ocw_test_issuer::TestBrowser::new().open(&url);
                });
                Ok(())
            }),
            data_dir: Some(dir.to_path_buf()),
        });
    run(&mut app, "account signin google");
    until(&mut app, "the account's workshop", |a| {
        let w = &a.world().resource::<WorkshopState>().wallet;
        w.account.as_ref().is_some_and(|a| a.online)
    });
    app
}

fn until(app: &mut App, what: &str, done: impl Fn(&App) -> bool) {
    for _ in 0..2000 {
        app.update();
        if done(app) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let s = app.world().resource::<WorkshopState>();
    panic!(
        "timed out waiting for {what}: {:?}, waiting {}, {:?}, {:#?}",
        s.wallet.account,
        s.waiting(),
        s.wallet.get("Rider").map(|g| g.active.clone()),
        view(app).page
    );
}

/// Money with an account, on *My bikes* (4T stage 4): a repair, a purchase
/// and a sale are booked once – pressed twice, answered slowly, with the
/// answer or the request lost on the way, given up and pressed again – and a
/// refused one says why and costs nothing.
#[test]
fn with_an_account_every_payment_happens_once() {
    use WorkshopPointerEvent::Page;
    use ocw_account_api::workshop::Reason;
    use ocw_test_issuer::{Fault, REPAIR};
    let dev = ocw_test_issuer::TestIssuer::start().unwrap();
    let dir = std::env::temp_dir().join(format!("ocw-ws-once-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut app = signed_in_app(&dev, &dir);
    let price = i64::from(REPAIR);
    let booked = |r: Reason| dev.with_garage(|_, l| l.iter().filter(|e| e.reason == r).count());
    // Two parts of the bike break; the workshop opened reads the garage.
    let break_it = |app: &mut App| {
        if view(app).open {
            leave(app);
            run(app, "menu close");
        }
        dev.with_garage(|g, _| {
            let id = g.active.clone();
            let b = g.bike_mut(&id).unwrap();
            for p in ["front_wheel", "rear_wheel"] {
                b.condition.insert(p.into(), 400);
            }
        });
        run(app, "workshop open");
        until(app, "the damage", |a| {
            let g = garage(a);
            g.active_bike().damaged().len() == 2
        });
        open_page(app, "my-bikes");
        dev.workshop_keys();
    };
    let idle = |a: &App| !a.world().resource::<WorkshopState>().waiting();

    // Pressed twice, answered slowly: the button waits, one repair.
    break_it(&mut app);
    let all = repairs(&app);
    assert_eq!(all.len(), 3, "all or one of the two: {all:?}");
    assert!(all[0].1.starts_with("Repair all"), "{all:?}");
    let had = balance(&app);
    dev.workshop_faults([Fault::Slow(400)]);
    point(&mut app, &[Page(all[0].0), Page(all[0].0)]);
    press(&mut app, all[0].0);
    assert!(!idle(&app), "the page waits");
    until(&mut app, "the slow answer", idle);
    assert_eq!(balance(&app), had - 2 * price);
    assert_eq!((dev.workshop_keys().len(), booked(Reason::Repair)), (1, 1));
    assert!(repairs(&app).is_empty(), "nothing is left to repair");

    // The answer gets lost: the app asks again by itself.
    break_it(&mut app);
    let had = balance(&app);
    dev.workshop_faults([Fault::AnswerLost]);
    let at = repairs(&app)[0].0;
    press(&mut app, at);
    until(&mut app, "the lost answer", idle);
    let keys = dev.workshop_keys();
    assert!(keys.len() == 2 && keys[0] == keys[1], "{keys:?}");
    assert_eq!(
        (balance(&app), booked(Reason::Repair)),
        (had - 2 * price, 2)
    );

    // The requests never arrive: the page says that nobody knows; pressed
    // again once the garage is there – still broken –, it is the same
    // request, and paid once.
    break_it(&mut app);
    let had = balance(&app);
    dev.workshop_faults([Fault::RequestLost, Fault::RequestLost, Fault::RequestLost]);
    let at = repairs(&app)[0].0;
    press(&mut app, at);
    until(&mut app, "giving up", |a| {
        page(a).buy.is_some_and(|b| b.refused.is_some())
    });
    let b = the_box(&app);
    let why = b.refused.unwrap();
    assert!(why.starts_with("No answer from your account."), "{why}");
    until(&mut app, "the account again", |a| {
        let w = &a.world().resource::<WorkshopState>().wallet;
        w.account.as_ref().is_some_and(|a| a.online)
    });
    assert_eq!((balance(&app), repairs(&app).len()), (had, 3));
    let at = repairs(&app)[0].0;
    press(&mut app, at);
    until(&mut app, "the repair", |a| idle(a) && repairs(a).is_empty());
    let keys = dev.workshop_keys();
    assert!(
        keys.len() == 4 && keys.iter().all(|k| *k == keys[0]),
        "{keys:?}"
    );
    assert_eq!(
        (balance(&app), booked(Reason::Repair)),
        (had - 2 * price, 3)
    );

    // Done, and no answer ever: the garage read afterwards shows it.
    break_it(&mut app);
    let had = balance(&app);
    dev.workshop_faults([Fault::AnswerLost, Fault::AnswerLost, Fault::AnswerLost]);
    let at = repairs(&app)[1].0;
    press(&mut app, at);
    until(&mut app, "the garage", |a| idle(a) && balance(a) != had);
    assert_eq!((balance(&app), booked(Reason::Repair)), (had - price, 4));
    let left = repairs(&app);
    assert_eq!(left.len(), 1, "the other wheel is still broken");
    assert!(left[0].1.starts_with("Repair the "), "{left:?}");

    // Refused: said, nothing paid.
    let had = balance(&app);
    dev.workshop_faults([Fault::Refused("The workshop is closed.".into())]);
    let at = repairs(&app)[0].0;
    press(&mut app, at);
    until(&mut app, "the refusal", |a| {
        page(a).buy.is_some_and(|b| b.refused.is_some())
    });
    let b = the_box(&app);
    assert_eq!(b.name, "Not done");
    assert_eq!(b.refused.unwrap(), "The workshop is closed.");
    assert_eq!((balance(&app), booked(Reason::Repair)), (had, 4));

    // A new bike: asked first; Yes twice buys one, its answer lost or not.
    dev.with_garage(|g, _| {
        let id = g.active.clone();
        g.bike_mut(&id).unwrap().condition.clear();
    });
    let bikes = |app: &App| garage(app).bikes.len();
    let n = bikes(&app);
    let cheap = (cat().parts.iter())
        .filter(|p| p.slot == Slot::Tyres && p.hearts > 0 && i64::from(p.hearts) < had)
        .min_by_key(|p| p.hearts)
        .unwrap();
    // (A bike of *My bikes* pressed: it rolls onto the stand.)
    let put_on = |app: &mut App, name: &str, id: &str| {
        open_page(app, "my-bikes");
        let (t, ..) = find(app, name);
        press(app, t);
        until(app, name, |a| {
            let s = a.world().resource::<WorkshopState>();
            let idle = !s.wallet.account.as_ref().is_some_and(|a| a.pending > 0);
            idle && garage(a).active == id && {
                let on = card(&page(a), name);
                on.is_some_and(|c| c.1.contains("on now"))
            }
        });
        frames(app, 30);
    };
    put_on(&mut app, "Road - standard", "road");
    assert_eq!(the_box(&app).name, "On the stand", "no word of hearts");
    dev.workshop_keys();
    open_page(&mut app, "tyres");
    let (t, ..) = find(&mut app, &short(&cheap.id));
    press(&mut app, t);
    press(&mut app, Target::Buy);
    frames(&mut app, 25);
    let q = the_box(&app);
    assert!(q.name.starts_with("Buy "), "asked first: {q:?}");
    assert!(q.place.unwrap().starts_with("Leaves you "));
    // The account charged the purchase, the answer was lost, then the
    // session expired before the first retry. All three are one request.
    assert_eq!(garage(&app).active, "road");
    dev.workshop_faults([Fault::AnswerLost, Fault::Expired]);
    point(&mut app, &[Page(Target::Yes), Page(Target::Yes)]);
    until(&mut app, "the purchase", |a| idle(a) && balance(a) != had);
    let keys = dev.workshop_keys();
    assert!(
        keys.len() == 3 && keys.iter().all(|k| k == &keys[0]),
        "{keys:?}"
    );
    let paid = i64::from(cheap.hearts);
    assert_eq!((balance(&app), booked(Reason::Purchase)), (had - paid, 1));

    // Sold on My bikes of another bike: the question says what it does;
    // No keeps it, Yes twice sells it once.
    put_on(&mut app, "Folding - city", "starter");
    let (t, word, _) = find(&mut app, &short(&cheap.id));
    assert_eq!(word, "other bike");
    press(&mut app, t);
    assert_eq!(the_box(&app).buttons[0].label, "Does not fit");
    press(&mut app, Target::Sell);
    frames(&mut app, 25);
    let q = the_box(&app);
    let lost = q.place.expect("what is lost");
    assert!(lost.contains("gets its basic part back"), "{lost}");
    assert!(lost.contains("You get back all you paid"), "{lost}");
    press(&mut app, Target::No);
    frames(&mut app, 5);
    assert_eq!((balance(&app), booked(Reason::Sale)), (had - paid, 0));
    press(&mut app, Target::Sell);
    frames(&mut app, 25);
    dev.workshop_keys();
    dev.workshop_faults([Fault::AnswerLost]);
    point(&mut app, &[Page(Target::Yes), Page(Target::Yes)]);
    until(&mut app, "the sale", |a| {
        idle(a) && balance(a) != had - paid
    });
    let keys = dev.workshop_keys();
    assert!(keys.len() == 2 && keys[0] == keys[1], "{keys:?}");
    assert_eq!((balance(&app), booked(Reason::Sale)), (had, 1));
    assert_eq!(bikes(&app), n);
    assert!(lines(&app).contains(&"Hearts: account".to_string()));

    // Signed out while an answer is lost: nothing of it is sent any more.
    break_it(&mut app);
    let had = dev.with_garage(|_, l| l.len());
    dev.workshop_faults([Fault::RequestLost]);
    let at = repairs(&app)[0].0;
    press(&mut app, at);
    until(&mut app, "the lost request", |_| {
        dev.workshop_keys().len() == 1
    });
    run(&mut app, "account signout");
    until(&mut app, "the local wallet", |a| {
        !a.world().resource::<WorkshopState>().wallet.is_account()
    });
    for _ in 0..150 {
        app.update();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(dev.workshop_keys().is_empty(), "not sent again");
    assert_eq!(dev.with_garage(|_, l| l.len()), had);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Regression (the list said *Not bought*, the hearts were gone): a page left
/// before the account has answered says that it waits, then what the account
/// did – bought or refused –, in the list and in the room, until the next
/// press.
#[test]
fn a_page_left_before_the_accounts_answer_says_what_it_was() {
    use ocw_test_issuer::Fault;
    let dev = ocw_test_issuer::TestIssuer::start().unwrap();
    let dir = std::env::temp_dir().join(format!("ocw-ws-left-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut app = signed_in_app(&dev, &dir);
    run(&mut app, "bikes.select road");
    until(&mut app, "the road bike", |a| garage(a).active == "road");
    run(&mut app, "workshop open");
    let idle = |a: &App| !a.world().resource::<WorkshopState>().waiting();
    let ask = |app: &mut App, name: &str, slot: Slot| {
        open_page(app, name);
        let part = cat()
            .for_slot(slot, ocw_core::BikeType::Road)
            .into_iter()
            .filter(|p| p.hearts > 0)
            .min_by_key(|p| p.hearts)
            .unwrap();
        let (t, ..) = find(app, &short(&part.id));
        press(app, t);
        press(app, Target::Buy);
        frames(app, 25);
        assert!(the_box(app).name.starts_with("Buy "), "{:?}", the_box(app));
        i64::from(part.hearts)
    };
    // Bought: Back in between.
    let had = balance(&app);
    let price = ask(&mut app, "tyres", Slot::Tyres);
    dev.workshop_faults([Fault::Slow(800)]);
    press(&mut app, Target::Yes);
    tap(&mut app, KeyCode::Escape);
    frames(&mut app, 3);
    assert_eq!(title(&app), None, "the list");
    assert_eq!(page(&app).above, [ocw_ui::workshop::order::WAITING]);
    until(&mut app, "the answer", idle);
    frames(&mut app, 5);
    let above = page(&app).above;
    assert!(
        above.len() == 1 && above[0].starts_with("Bought the "),
        "{above:?}"
    );
    assert_eq!(balance(&app), had - price);
    let on = garage(&app).equipped("road", Slot::Tyres).is_some();
    assert!(on, "and it is on the bike");
    // The next press takes the line away.
    tap(&mut app, KeyCode::ArrowDown);
    frames(&mut app, 3);
    assert!(page(&app).above.is_empty(), "{:?}", page(&app).above);

    // Refused: said there too, nothing paid.
    let had = balance(&app);
    ask(&mut app, "saddle", Slot::Saddle);
    dev.workshop_faults([Fault::Refused("The workshop is closed.".into())]);
    point(
        &mut app,
        &[
            WorkshopPointerEvent::Page(Target::Yes),
            WorkshopPointerEvent::Page(Target::Back),
        ],
    );
    until(&mut app, "the refusal", |a| {
        page(a)
            .above
            .iter()
            .any(|l| l == "Not done: The workshop is closed.")
    });
    assert_eq!((balance(&app), page(&app).above.len()), (had, 1));

    // Into the room: its line says it.
    let price = ask(&mut app, "saddle", Slot::Saddle);
    dev.workshop_faults([Fault::Slow(800)]);
    press(&mut app, Target::Yes);
    run(&mut app, "workshop room");
    until(&mut app, "the answer in the room", |a| {
        idle(a) && view(a).caption.is_some()
    });
    let said = view(&app).caption.unwrap();
    assert!(said.starts_with("Bought the "), "{said}");
    assert_eq!(balance(&app), had - price);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Regression: a bike put on the stand that the account did not take – no
/// answer, or refused – stayed there while the ride took the other one, and a
/// second press did nothing. The stand shows the garage's bike again, and the
/// second press puts the other one there.
#[test]
fn the_stand_has_the_bike_that_is_ridden() {
    use ocw_test_issuer::Fault;
    let dev = ocw_test_issuer::TestIssuer::start().unwrap();
    let dir = std::env::temp_dir().join(format!("ocw-ws-stand-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut app = signed_in_app(&dev, &dir);
    run(&mut app, "bikes.select road");
    until(&mut app, "the road bike", |a| garage(a).active == "road");
    run(&mut app, "workshop open");
    open_page(&mut app, "my-bikes");
    let stand = |a: &App| {
        let v = view(a);
        v.bikes[v.stand].profile
    };
    assert_eq!(stand(&app), ProfileId::Road);
    let word = |app: &mut App, name: &str| find(app, name).1;
    for faults in [
        vec![Fault::RequestLost, Fault::RequestLost, Fault::RequestLost],
        vec![Fault::Refused("The workshop is closed.".into())],
    ] {
        dev.workshop_faults(faults);
        let (t, ..) = find(&mut app, "Road - aero");
        press(&mut app, t);
        until(&mut app, "the bike on the stand", |a| {
            stand(a) == ProfileId::RoadAero
        });
        until(&mut app, "no", |a| {
            page(a).buy.is_some_and(|b| b.refused.is_some())
        });
        frames(&mut app, 3);
        assert_eq!(garage(&app).active, "road");
        assert_eq!(stand(&app), ProfileId::Road, "the one that is ridden");
        assert!(word(&mut app, "Road - standard").contains("on now"));
        assert!(!word(&mut app, "Road - aero").contains("on now"));
        until(&mut app, "the account again", |a| {
            let w = &a.world().resource::<WorkshopState>().wallet;
            w.account.as_ref().is_some_and(|a| a.online)
        });
    }
    // Pressed again: there, and ridden.
    let (t, ..) = find(&mut app, "Road - aero");
    press(&mut app, t);
    until(&mut app, "the other bike", |a| {
        garage(a).active == "road-aero" && stand(a) == ProfileId::RoadAero
    });
    frames(&mut app, 30);
    // Two in a row, answered late: the last one stays.
    dev.workshop_faults([Fault::Slow(1500), Fault::Slow(300)]);
    let (t, ..) = find(&mut app, "Gravel");
    press(&mut app, t);
    until(&mut app, "the gravel bike", |a| {
        stand(a) == ProfileId::Gravel && view(a).swap.is_none()
    });
    let (t, ..) = find(&mut app, "Road - standard");
    press(&mut app, t);
    until(&mut app, "the road bike", |a| garage(a).active == "road");
    frames(&mut app, 100);
    assert_eq!(stand(&app), ProfileId::Road);
    // By the console: the stand follows.
    run(&mut app, "bikes.select road-aero");
    until(&mut app, "the stand", |a| {
        garage(a).active == "road-aero" && stand(a) == ProfileId::RoadAero
    });
    press(&mut app, Target::GoRide);
    until(&mut app, "the ride", |a| !view(a).open);
    frames(&mut app, 5);
    let rides = ocw_ui::profiles::local_rider(app.world()).bike();
    assert_eq!(rides, ProfileId::RoadAero);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Regression (a bike for nothing): the frame under a bought bike is not sold
/// on its own – the page offers no *Sell* for it, the console refuses –,
/// signed out and with an account; the bike is, once, for what it cost.
#[test]
fn a_bought_bike_is_sold_whole() {
    let dev = ocw_test_issuer::TestIssuer::start().unwrap();
    let dir = std::env::temp_dir().join(format!("ocw-ws-frame-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for account in [false, true] {
        let mut app = if account {
            let mut app = signed_in_app(&dev, &dir);
            dev.set_hearts(9000);
            app.world()
                .resource::<crate::account::Account>()
                .sync_workshop();
            until(&mut app, "the hearts", |a| balance(a) == 9000);
            app
        } else {
            let mut app = app();
            run(&mut app, "hearts.grant 9000");
            app
        };
        let idle = |a: &App| {
            let s = a.world().resource::<WorkshopState>();
            !s.wallet.account.as_ref().is_some_and(|a| a.pending > 0)
        };
        let had = balance(&app);
        let n = garage(&app).bikes.len();
        run(&mut app, "bikes.buy frame.road.upper");
        until(&mut app, "the bike", |a| garage(a).bikes.len() == n + 1);
        let id = garage(&app).bikes[n].id.clone();
        run(&mut app, &format!("bikes.select {id}"));
        until(&mut app, "it on the stand", |a| garage(a).active == id);
        run(&mut app, "workshop open");
        open_page(&mut app, "frame");
        if let Some((t, ..)) = card(&page(&app), &short("frame.road.upper")) {
            press(&mut app, t);
            frames(&mut app, 25);
        }
        let sells = |a: &App| {
            let b = page(a).buy;
            b.is_some_and(|b| b.buttons.iter().any(|b| b.target == Target::Sell))
        };
        assert!(!sells(&app), "account {account}: {:?}", page(&app).buy);
        let paid = balance(&app);
        let item = *garage(&app).bikes[n].parts.get("frame").expect("its frame");
        run(&mut app, &format!("workshop.sell {item}"));
        until(&mut app, "the refusal", idle);
        assert_eq!((balance(&app), garage(&app).bikes.len()), (paid, n + 1));
        open_page(&mut app, "my-bikes");
        let label = garage(&app).label(cat(), garage(&app).bike(&id).unwrap());
        let (t, ..) = find(&mut app, &label);
        press(&mut app, t);
        frames(&mut app, 5);
        assert!(sells(&app), "account {account}: the bike");
        press(&mut app, Target::Sell);
        frames(&mut app, 25);
        press(&mut app, Target::Yes);
        until(&mut app, "the sale", |a| {
            idle(a) && garage(a).bikes.len() == n
        });
        assert_eq!(balance(&app), had, "account {account}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// *My bikes* signed out (4T stage 4), a rider's whole round: the bike in
/// numbers and whose hearts these are; a part fetched from another bike by
/// its button, twice pressed moved once; sold after a question that says
/// what is lost; every broken part repaired alone or all at once, each paid
/// once.
#[test]
fn my_bikes_is_the_one_place_for_the_garage() {
    use WorkshopPointerEvent::Page;
    let mut app = app();
    run(&mut app, "hearts.grant 5000");
    run(
        &mut app,
        "workshop.buy tyres.road.performance --bike road-aero",
    );
    run(&mut app, "workshop open");
    open_page(&mut app, "my-bikes");
    let l = lines(&app);
    assert!(l[0].contains(" kg · CdA 0."), "{l:?}");
    assert_eq!(l[1], "Hearts: local test wallet");
    assert!(!page(&app).hearts.contains("wallet"));

    let on = |app: &App, bike: &str| {
        let g = garage(app);
        g.equipped(bike, Slot::Tyres).map(|i| i.part.clone())
    };
    let had = balance(&app);
    let (t, word, _) = find(&mut app, &short("tyres.road.performance"));
    assert_eq!(word, "other bike");
    press(&mut app, t);
    frames(&mut app, 5);
    assert_eq!(on(&app, "road"), None, "a press moves nothing");
    let b = the_box(&app);
    assert!(b.place.unwrap().starts_with("Now on: "));
    let words: Vec<_> = b.buttons.iter().map(|b| b.label.as_str()).collect();
    assert_eq!(words[0], "Move it here");
    assert!(words[1].starts_with("Sell"), "{words:?}");
    point(&mut app, &[Page(Target::Buy), Page(Target::Buy)]);
    frames(&mut app, 5);
    assert_eq!(on(&app, "road").as_deref(), Some("tyres.road.performance"));
    assert_eq!((on(&app, "road-aero"), balance(&app)), (None, had));
    // On this bike it has its row, not a place among the others.
    assert!(card(&page(&app), &short("tyres.road.performance")).is_none());

    // Taken off it is spare, and sold here.
    run(&mut app, "workshop.unequip tyres");
    let (t, word, _) = find(&mut app, &short("tyres.road.performance"));
    assert_eq!(word, "yours");
    press(&mut app, t);
    assert_eq!(the_box(&app).buttons[0].label, "Fit it");
    press(&mut app, Target::Sell);
    frames(&mut app, 20);
    let q = the_box(&app);
    assert_eq!(q.place.unwrap(), "You get back all you paid, 164 ♥.");
    assert_eq!(view(&app).page_focus.map(|f| f.0), Some(Target::No));
    point(&mut app, &[Page(Target::Yes), Page(Target::Yes)]);
    frames(&mut app, 5);
    assert_eq!(balance(&app), had + 164);
    assert!(garage(&app).items.is_empty());

    // Broken: one alone, then the rest.
    for d in ocw_sim::damage::Part::ALL {
        run(&mut app, &format!("workshop.damage {} 40", d.id()));
    }
    let all = repairs(&app);
    let n = ocw_sim::damage::Part::ALL.len();
    assert_eq!(all.len(), n + 1, "{all:?}");
    let had = balance(&app);
    point(&mut app, &[Page(all[1].0), Page(all[1].0)]);
    frames(&mut app, 3);
    assert_eq!(garage(&app).bike("road").unwrap().damaged().len(), n - 1);
    let one = had - balance(&app);
    assert!(one > 0);
    frames(&mut app, 30);
    let whole = repairs(&app)[0].clone();
    point(&mut app, &[Page(whole.0), Page(whole.0)]);
    frames(&mut app, 3);
    assert!(garage(&app).bike("road").unwrap().damaged().is_empty());
    let sum = had - one - balance(&app);
    let say = format!("Repair all · {}", ocw_core::hearts::format(sum));
    assert_eq!(whole.1, say, "paid what it said");
    assert!(repairs(&app).is_empty());
}

/// *Your colour* (the menu's Bike page had it as *Frame colour*): every bike
/// without a paint of its own has it, at once and in the rider kept.
#[test]
fn your_colour_is_on_every_unpainted_bike() {
    let mut app = app();
    run(&mut app, "workshop.paint #1F4FA3 --bike road-aero");
    run(&mut app, "workshop open");
    open_page(&mut app, "frame");
    press(&mut app, Target::More);
    frames(&mut app, 5);
    let green = ocw_core::bike::PALETTE
        .into_iter()
        .find(|c| *c != ocw_ui::profiles::local_rider(app.world()).look().frame)
        .unwrap();
    let title = "Your colour";
    let p = page(&app);
    let (group, at) = (p.blocks.iter())
        .find_map(|b| match b {
            BlockView::Colours {
                group,
                title: t,
                squares,
                ..
            } if t == title => squares
                .iter()
                .find(|q| q.colour == green)
                .map(|q| (*group, q.at)),
            _ => None,
        })
        .expect("the colour under More");
    press(&mut app, Target::Choice { group, at });
    frames(&mut app, 5);
    assert_eq!(
        ocw_ui::profiles::local_rider(app.world()).look().frame,
        green
    );
    // (The folding bike comes in a blue of its own.)
    let v = view(&app);
    for b in &v.bikes {
        let own = matches!(b.profile, ProfileId::RoadAero | ProfileId::Folding);
        assert_eq!(b.paint.is_none(), !own, "{:?}", b.profile);
    }
}

/// The feminine bodies and the kit's cut in the dressing room (spec 14
/// Phase 4, 4S F2, 4R): the base body's five pictures have a name
/// (Body A …); under the pointer one is only shown, a press applies it (and
/// keeps it in the rider); the jersey's *Cut* steps automatic → standard →
/// women's with + and is kept once it rests – on any body.
#[test]
fn a_feminine_body_and_the_womens_cut_are_chosen_by_a_press() {
    use ocw_core::{BaseBody, KitCut};
    let mut app = app();
    to_mirror(&mut app);
    open_page(&mut app, "body");
    let bodies = (page(&app).targets().iter())
        .filter(|(_, n)| n.starts_with("Body "))
        .count();
    assert!(bodies >= 4, "named: {:#?}", page(&app).targets());
    let curvy = BaseBody::ALL
        .iter()
        .position(|b| *b == BaseBody::BCurvy)
        .unwrap();
    let riding = |app: &App| app.world().resource::<RiderProfiles>().riding.look();
    // A hover previews only (4R).
    let name = page(&app).blocks.iter().find_map(|b| match b {
        BlockView::Pictures { group, .. } => Some(*group),
        _ => None,
    });
    let curvy = Target::Choice {
        group: name.unwrap(),
        at: curvy,
    };
    hover(&mut app, Some(curvy));
    assert_eq!(
        view(&app).rider.unwrap().look.character.base,
        BaseBody::BCurvy
    );
    assert_eq!(
        riding(&app).character.base,
        BaseBody::A,
        "a hover only previews"
    );
    // A press applies it.
    press(&mut app, curvy);
    let look = riding(&app);
    assert_eq!(look.character.base, BaseBody::BCurvy);
    assert!(
        ocw_assets::figure::Figure::of(&look).women_cut,
        "the automatic cut on a feminine body is the women's"
    );
    // The cut in the jersey designer: back to body A first (any body may
    // wear either cut).
    run(&mut app, "character --body a");
    run(&mut app, "workshop.page jersey --more");
    frames(&mut app, 45);
    step(&mut app, "Cut", 2);
    assert_eq!(value(&app, "Cut").1, "Women's");
    assert_eq!(riding(&app).design.cut, KitCut::Auto, "not yet");
    frames(&mut app, 40);
    let look = riding(&app);
    assert_eq!(look.design.cut, KitCut::Women);
    assert_eq!(look.character.base, BaseBody::A);
    assert!(ocw_assets::figure::Figure::of(&look).women_cut);
}

/// The face's female-to-male slider and the make-up (spec 14 Phase 4, 4S
/// F3, 4R): the slider starts on the male end (today's face), the arrows
/// move it, it is kept once it rests; the lip colour and the eyeliner show
/// under the pointer and are kept by a press.
#[test]
fn the_face_slider_and_the_makeup_are_chosen_by_a_press() {
    use ocw_core::character::{EYELINERS, FACE_SLIDER_MALE, LIP_MAKEUP};
    let mut app = app();
    to_mirror(&mut app);
    let riding = |app: &App| app.world().resource::<RiderProfiles>().riding.look();
    assert_eq!(riding(&app).character.face_slider, FACE_SLIDER_MALE);
    run(&mut app, "workshop.dress character female-to-male");
    frames(&mut app, 45);
    assert!(matches!(view(&app).page_focus, Some((Target::Value(_), _))));
    for _ in 0..3 {
        tap(&mut app, KeyCode::ArrowLeft);
    }
    let shown = |app: &App| view(app).rider.unwrap().look.character;
    assert_eq!(shown(&app).face_slider, FACE_SLIDER_MALE - 3);
    assert_eq!(riding(&app).character.face_slider, FACE_SLIDER_MALE);
    tap(&mut app, KeyCode::Enter);
    frames(&mut app, 3);
    assert_eq!(riding(&app).character.face_slider, FACE_SLIDER_MALE - 3);
    // The lip colour and the eyeliner: a hover shows, a press keeps.
    let red = 1 + LIP_MAKEUP.iter().position(|(n, _)| *n == "Red").unwrap();
    for (slot, at) in [("lip-colour", red), ("eyeliner", 2)] {
        run(&mut app, &format!("workshop.dress character {slot}"));
        frames(&mut app, 45);
        let Some((Target::Choice { group, .. }, _)) = view(&app).page_focus else {
            panic!("{slot}: {:?}", view(&app).page_focus);
        };
        let t = Target::Choice { group, at };
        let of = |c: ocw_core::Character| {
            usize::from(if slot == "eyeliner" {
                c.eyeliner
            } else {
                c.lip_makeup
            })
        };
        hover(&mut app, Some(t));
        assert_eq!(of(shown(&app)), at);
        assert_eq!(of(riding(&app).character), 0, "a hover only previews");
        press(&mut app, t);
        assert_eq!(of(riding(&app).character), at);
    }
    let c = riding(&app).character;
    assert_eq!((c.face_slider, c.lip_makeup, c.eyeliner), (7, red as u8, 2));
    assert_eq!(c.liner_colour(), Some(EYELINERS[1].1));
}

/// The fringe, the hair tie and the F4 hair styles (spec 14 Phase 4, 4S F4,
/// 4R): the hair page holds all 29 styles over its sheets; a style or a tie
/// colour shows under the pointer, a press keeps it; the fringe is a
/// switch.
#[test]
fn the_f4_hair_the_fringe_and_the_hair_tie_are_chosen_by_a_press() {
    use ocw_core::character::HAIR_TIES;
    let mut app = app();
    to_mirror(&mut app);
    let riding = |app: &App| app.world().resource::<RiderProfiles>().riding.look();
    let before = riding(&app).character;
    open_page(&mut app, "hair");
    let boxer = ocw_core::character::HAIR_STYLES
        .iter()
        .position(|s| *s == "Boxer braids")
        .unwrap();
    let (style, ..) = find(&mut app, "Boxer braids");
    hover(&mut app, Some(style));
    assert_eq!(view(&app).rider.unwrap().look.character.hair, boxer as u8);
    assert_eq!(
        riding(&app).character.hair,
        before.hair,
        "a hover only previews"
    );
    press(&mut app, style);
    assert_eq!(riding(&app).character.hair, boxer as u8);
    // The hair tie: none of its own first (the hair's colour, darker).
    run(&mut app, "workshop.dress character hair-tie");
    frames(&mut app, 45);
    let pink = HAIR_TIES.iter().position(|(n, _)| *n == "Pink").unwrap();
    let Some((Target::Choice { group, .. }, _)) = view(&app).page_focus else {
        panic!("{:?}", view(&app).page_focus);
    };
    let tie = Target::Choice { group, at: pink };
    hover(&mut app, Some(tie));
    assert_eq!(riding(&app).character.hair_tie, 0, "a hover only previews");
    press(&mut app, tie);
    assert_eq!(riding(&app).character.hair_tie, pink as u8);
    // The fringe.
    run(&mut app, "workshop.dress character fringe");
    frames(&mut app, 45);
    assert!(!riding(&app).character.fringe);
    let Some((Target::Value(group), _)) = view(&app).page_focus else {
        panic!("{:?}", view(&app).page_focus);
    };
    press(&mut app, Target::Step { group, by: 1 });
    frames(&mut app, 40);
    let c = riding(&app).character;
    assert!(c.fringe);
    assert_eq!((c.hair, c.hair_tie), (boxer as u8, pink as u8));
}

/// What the *Rider* tab's row opens: the page of who rides, over the
/// workshop. Its changes are on the rider at once; Back is the *Rider* tab
/// again, and the steering stays held.
#[test]
fn name_height_and_weight_open_the_riders_own_page_and_back_is_the_tab() {
    use ocw_client::menu::{model::Page, pages::Page as Sub};
    use ocw_ui::menu::MenuState;
    let menu = |app: &App| app.world().resource::<MenuState>().menu.page();
    let rider = |app: &App| ocw_ui::profiles::local_rider(app.world());
    let mut app = app();
    open_from_menu(&mut app);
    press(&mut app, Target::Tab(2));
    let t = row(&app, "Name, height, weight");
    press(&mut app, t);
    frames(&mut app, 30);
    assert_eq!(menu(&app), Some(Page::Sub(Sub::OwnRider)));
    let v = app.world().resource::<ocw_render::menu::MenuView>().clone();
    let names = ["Name", "Height", "Weight", "Back"];
    let same = v.items.iter().zip(names).all(|(i, n)| i.starts_with(n));
    assert!(same && v.items.len() == 4, "{:?}", v.items);
    assert!(view(&app).open, "the workshop is under it");
    assert!(view(&app).under_menu, "its list does not show through");
    // The dice's name; one centimetre more.
    let before = rider(&app);
    tap(&mut app, KeyCode::Enter);
    frames(&mut app, 3);
    let after = rider(&app);
    assert_ne!(after.name, before.name);
    assert!(ocw_core::name::check(&after.name).is_ok(), "{}", after.name);
    tap(&mut app, KeyCode::ArrowDown);
    tap(&mut app, KeyCode::ArrowRight);
    frames(&mut app, 3);
    let height = rider(&app).height_cm.expect("a height");
    run(&mut app, "riders.own --weight 61");
    let kept = app.world().resource::<RiderProfiles>().riders.active();
    assert_eq!(
        (kept.name.as_str(), kept.weight_kg, kept.height_cm),
        (after.name.as_str(), 61.0, Some(height))
    );
    // The garage and the hearts came along.
    let s = app.world().resource::<WorkshopState>();
    assert_eq!(s.wallet.balance(&after.name), START);
    assert!(s.wallet.get("Rider").is_none(), "no second garage");
    tap(&mut app, KeyCode::Escape);
    frames(&mut app, 5);
    assert_eq!(menu(&app), None);
    let p = page(&app);
    assert_eq!((p.tabs.1, &p.title), (2, &None));
    assert!(!view(&app).under_menu, "the list shows again");
    assert_eq!(
        *app.world().resource::<InputContext>(),
        InputContext::Workshop
    );
    let c = &app.world().resource::<ClientState>().0;
    assert!(c.steering_held(), "still in the workshop");
}

/// A rider someone turned by hand turns back when another row, tab or the
/// list opens: a jersey tried on after a look at the shoes is seen from the
/// front again.
#[test]
fn a_turned_rider_turns_back_when_something_else_opens() {
    let mut app = app();
    let yaw = |app: &App| view(app).rider.as_ref().expect("the rider").yaw;
    let turn = |app: &mut App| {
        let was = yaw(app);
        for _ in 0..5 {
            let mut s = app.world_mut().resource_mut::<WorkshopState>();
            s.queued.push(Act::Orbit(Vec2::new(0.5, 0.0), 0.0));
            app.update();
        }
        assert!((yaw(app) - was).abs() > 2.0, "turned by hand");
    };
    open_from_menu(&mut app);
    press(&mut app, Target::Tab(1));
    frames(&mut app, 90);
    let list = yaw(&app);
    let jersey = row(&app, "Jersey");
    press(&mut app, jersey);
    frames(&mut app, 90);
    let front = yaw(&app);
    let near = |app: &App, want: f32, what: &str| {
        let d = (yaw(app) - want).abs();
        assert!(d < 0.05, "{what}: {} rad, not {want}", yaw(app));
    };
    // A page left for the list.
    turn(&mut app);
    press(&mut app, Target::Back);
    frames(&mut app, 90);
    near(&app, list, "the list");
    // The list left for a page.
    turn(&mut app);
    press(&mut app, jersey);
    frames(&mut app, 90);
    near(&app, front, "the page");
    // Another tab.
    turn(&mut app);
    press(&mut app, Target::Tab(2));
    frames(&mut app, 90);
    let rider_tab = yaw(&app);
    press(&mut app, Target::Tab(1));
    frames(&mut app, 90);
    near(&app, list, "the clothes again");
    turn(&mut app);
    press(&mut app, Target::Tab(2));
    frames(&mut app, 90);
    near(&app, rider_tab, "the rider's tab");
}

/// The old names work from *On the bike* and from the photo wall too: the
/// panel is there with what they name.
#[test]
fn the_old_names_work_on_the_bike_and_at_the_photo_wall() {
    let mut app = app();
    run(&mut app, "workshop open");
    for from in ["workshop.dress try-on", "workshop photos"] {
        for (line, tab, page_title) in [
            ("workshop station 3", 0, None),
            ("workshop.dress torso jersey", 1, Some("Jersey")),
            ("workshop.page wheels", 0, Some("Wheels & tyres")),
            ("workshop mirror", 1, None),
        ] {
            run(&mut app, from);
            frames(&mut app, 60);
            let v = scene(&app).view();
            let there = matches!(v, camera::View::TryOn | camera::View::PhotoWall);
            assert!(there, "{from}: {v:?}");
            run(&mut app, line);
            frames(&mut app, 60);
            let p = page(&app);
            let at = (p.tabs.1, p.title.as_deref());
            assert_eq!(at, (tab, page_title), "{from}, {line}");
            let v = scene(&app).view();
            assert!(v.shot().is_some(), "{from}, {line}: {v:?}");
        }
    }
    // Everything of a line counts, also from the wall.
    run(&mut app, "workshop photos");
    run(&mut app, "workshop.dress try-on");
    frames(&mut app, 60);
    assert_eq!(scene(&app).view(), camera::View::TryOn);
}

/// A double tap on a row (a phone, 200 ms) opens its page and presses
/// nothing on it; a tap elsewhere, or a later one there, does.
#[test]
fn a_double_tap_on_a_row_presses_nothing_on_the_page() {
    let mut app = app();
    open_from_menu(&mut app);
    press(&mut app, Target::Tab(1));
    frames(&mut app, 60);
    let at = Vec2::new(1000.0, 300.0);
    app.insert_resource(ocw_render::workshop_page::PagePointer::owning());
    // (The panel's own taps: it owns the finger, and reports the target.)
    let tap_on = |app: &mut App, at: Vec2, t: Target| {
        touch(app, TouchPhase::Started, 1, at);
        let end = TouchInput {
            phase: TouchPhase::Ended,
            position: at,
            window: Entity::PLACEHOLDER,
            force: None,
            id: 1,
        };
        app.world_mut().write_message(end);
        press(app, t);
    };
    let jersey = row(&app, "Jersey");
    let worn = |app: &App| ocw_ui::profiles::local_rider(app.world()).look();
    let before = worn(&app);
    tap_on(&mut app, at, jersey);
    assert_eq!(title(&app).as_deref(), Some("Jersey"));
    let p = page(&app);
    let other = p.blocks.iter().find_map(|b| match b {
        BlockView::Pictures { group, cards, .. } => {
            let c = cards.iter().find(|c| c.tone != Tone::On && c.at > 0)?;
            Some(Target::Choice {
                group: *group,
                at: c.at,
            })
        }
        _ => None,
    });
    let other = other.expect("another jersey");
    frames(&mut app, 7);
    tap_on(&mut app, at, other);
    frames(&mut app, 5);
    assert_eq!(worn(&app), before, "the second tap changed the look");
    tap_on(&mut app, at, Target::Back);
    assert_eq!(title(&app).as_deref(), Some("Jersey"), "nor went back");
    frames(&mut app, 25);
    // A press of its own.
    tap_on(&mut app, at, Target::Back);
    assert_eq!(title(&app), None);
    // Somewhere else at once is no double tap.
    tap_on(&mut app, at + Vec2::new(0.0, 200.0), Target::Tab(2));
    assert_eq!(page(&app).tabs.1, 2);
}

/// ... and on the row that opens the menu's page: the second tap does not
/// roll the dice for a new name.
#[test]
fn a_double_tap_on_name_height_weight_keeps_the_name() {
    use ocw_render::menu::{MenuPointer, MenuPointerEvent};
    let mut app = app();
    open_from_menu(&mut app);
    press(&mut app, Target::Tab(2));
    let t = row(&app, "Name, height, weight");
    press(&mut app, t);
    frames(&mut app, 4);
    let click = |app: &mut App| {
        let mut p = app.world_mut().resource_mut::<MenuPointer>();
        p.0.push(MenuPointerEvent::Click(0));
        frames(app, 4);
    };
    let name = |app: &App| ocw_ui::profiles::local_rider(app.world()).name;
    click(&mut app);
    assert_eq!(name(&app), "Rider");
    frames(&mut app, 25);
    click(&mut app);
    assert_ne!(name(&app), "Rider", "a tap of its own does");
}

/// *Go Ride!* pressed while the bike is still on its way to the stand
/// leaves once it is there, on that bike.
#[test]
fn go_ride_during_the_swap_waits_for_the_bike() {
    let mut app = app();
    open_from_menu(&mut app);
    run(&mut app, "workshop room");
    frames(&mut app, 60);
    let i = {
        let s = app.world().resource::<WorkshopState>();
        let g = s.wallet.get("Rider").unwrap();
        g.bikes
            .iter()
            .position(|b| b.profile() == ProfileId::Gravel)
            .unwrap()
    };
    let layout = ocw_assets::workshop::layout(7);
    let pose = scene(&app).pose(&layout);
    let hook = layout.hooks[i].bike.0;
    let at = pose.to_screen(Vec2::new(1280.0, 720.0), hook).unwrap();
    touch(&mut app, TouchPhase::Started, 1, at);
    touch(&mut app, TouchPhase::Ended, 1, at);
    frames(&mut app, 25);
    assert!(scene(&app).swap.is_some(), "on its way");
    press(&mut app, Target::GoRide);
    assert!(view(&app).open, "not yet");
    frames(&mut app, 120);
    assert!(!view(&app).open, "riding");
    let s = app.world().resource::<WorkshopState>();
    let g = s.wallet.get("Rider").unwrap();
    assert_eq!(g.active_bike().profile(), ProfileId::Gravel);
}
