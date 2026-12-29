//! Subscribed rides (spec 3.2.8 stage 9) as the rider meets them: *Subscribe*
//! on the card, the marks, what is remembered, and the line with *Join* when
//! the room opens – in the start room, on a page, in the workshop and in a
//! ride, which it never ends by itself. Headless, with the desktop's plugins;
//! where the line is drawn is a fixed place here (its layout has its own
//! tests, `ocw_render::ride_line`).

use std::path::Path;

use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use ocw_client::menu::model::{Action, Page};
use ocw_client::menu::open_rooms::key_of;
use ocw_client::menu::pages::Page as Sub;
use ocw_render::junction_clear::JunctionClearSet;
use ocw_render::menu::MenuPointerEvent;
use ocw_render::ride_line::{RideLineBoxes, RideLineText, RideLineView};
use ocw_render::workshop::WorkshopView;
use ocw_ui::menu::MenuState;
use ocw_ui::menu_walk::{Driver, Via};
use ocw_ui::planned::ServerRides;
use ocw_ui::ride_line::RideLine;
use ocw_ui::workshop::WorkshopState;

use crate::open_rooms_tests::{info, point, wait};
use crate::planned_rides_tests::{HOUR, NOW, ride, second};
use crate::planned_wait_tests::{MIN, ROOM, Said, Test, Wrong, card, done, hears, queue, with};
use crate::room_list_tests::{frames, page, riding, until, view};
use crate::room_tests::run;
use crate::walk_tests::{app_with, temp};

const BODY: Rect = Rect {
    min: Vec2::new(300.0, 20.0),
    max: Vec2::new(900.0, 100.0),
};
const JOIN: Vec2 = Vec2::new(650.0, 60.0);
const AWAY: Vec2 = Vec2::new(820.0, 60.0);
/// While its line stands the server is asked for a ride's room every 60 to
/// 90 s: the app knows what became of it after this many seconds at most.
const ASKED_S: f64 = 91.0;

/// How much lower the line stands, and whether it finds no place.
#[derive(Resource, Default)]
struct Place {
    lower: f32,
    none: bool,
}

/// The line as if it were laid out there.
fn laid_out(view: Res<RideLineView>, place: Res<Place>, mut boxes: ResMut<RideLineBoxes>) {
    let by = Vec2::new(0.0, place.lower);
    let near = |p: Vec2| Rect::from_center_half_size(p + by, Vec2::new(60.0, 24.0));
    *boxes = match view.0.as_ref().filter(|_| !place.none) {
        Some(l) => RideLineBoxes {
            body: Some(Rect::from_corners(BODY.min + by, BODY.max + by)),
            join: l.join.is_some().then(|| near(JOIN)),
            away: Some(near(AWAY)),
        },
        None => default(),
    };
}

fn app(dir: &Path) -> App {
    let mut app = app_with(dir, &["--start-room"]);
    ocw_ui::input_effect::add_touches(&mut app);
    app.add_plugins(ocw_ui::start_cover::StartCoverPlugin);
    app.init_resource::<Place>();
    app.add_systems(PostUpdate, laid_out.after(JunctionClearSet));
    app
}

/// The app in its list; the room of the *Tuesday ride* opens in `opens` (ms).
fn test(dir: &Path, opens: i64) -> Test {
    with(app(dir), opens)
}

/// … and the rider has subscribed to it.
fn subscribed(dir: &Path, opens: i64) -> Test {
    let mut t = test(dir, opens);
    queue(&mut t.app, Action::OpenSub(Sub::PlannedRides));
    wait(&mut t.app, 1.0);
    run(
        &mut t.app,
        &[&format!("planned.subscribe {} on", key_of("7"))],
    );
    assert!(rides(&t.app).is_subscribed(key_of("7")));
    queue(&mut t.app, Action::Show(Page::Room));
    wait(&mut t.app, 1.0);
    t
}

fn rides(app: &App) -> &ocw_client::menu::planned::Planned {
    &app.world().resource::<ServerRides>().0
}

fn line(app: &App) -> Option<RideLineText> {
    app.world().resource::<RideLineView>().0.clone()
}

fn tones(app: &App) -> u32 {
    app.world().resource::<RideLine>().tones
}

/// The file of the subscriptions once it says so. A thread writes it, which
/// a busy machine may let wait: only the clock on the wall counts here.
fn kept(file: &Path, says: impl Fn(&str) -> bool) -> String {
    let t = std::time::Instant::now();
    loop {
        let text = std::fs::read_to_string(file);
        if let Ok(text) = &text
            && !text.is_empty()
            && says(text)
        {
            return text.clone();
        }
        assert!(t.elapsed().as_secs() < 60, "not kept: {text:?}");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// Until the line has come; seconds.
fn comes(t: &mut Test) -> RideLineText {
    for _ in 0..180 {
        if let Some(l) = line(&t.app) {
            return l;
        }
        wait(&mut t.app, 0.5);
    }
    panic!("no line in 90 s: {:?}", page(&t.app));
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum With {
    Key,
    Pad,
    Mouse,
    Finger,
}
const ALL: [With; 4] = [With::Key, With::Pad, With::Mouse, With::Finger];

/// One press on *Join* (`true`) or *Not now*.
fn press(app: &mut App, by: With, join: bool) {
    let lower = Vec2::new(0.0, app.world().resource::<Place>().lower);
    let at = lower + if join { JOIN } else { AWAY };
    match by {
        With::Key => {
            let k = if join { KeyCode::F9 } else { KeyCode::F8 };
            app.world_mut()
                .resource_mut::<ButtonInput<KeyCode>>()
                .press(k);
            app.update();
            let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
            keys.release(k);
            keys.clear();
        }
        With::Pad => {
            let pad = app.world_mut().spawn(Gamepad::default()).id();
            let b = if join {
                GamepadButton::South
            } else {
                GamepadButton::East
            };
            let on = |app: &mut App, f: &dyn Fn(&mut ButtonInput<GamepadButton>)| {
                let mut g = app.world_mut().get_mut::<Gamepad>(pad).unwrap();
                f(g.digital_mut());
                app.update();
                let mut g = app.world_mut().get_mut::<Gamepad>(pad).unwrap();
                g.digital_mut().clear();
            };
            on(app, &|d| d.press(GamepadButton::Select));
            on(app, &|d| d.press(b));
            on(app, &|d| d.release(b));
            on(app, &|d| d.release(GamepadButton::Select));
            app.world_mut().entity_mut(pad).despawn();
        }
        With::Mouse => {
            let mut w = Window::default();
            w.set_cursor_position(Some(at));
            let w = app.world_mut().spawn((w, PrimaryWindow)).id();
            app.world_mut()
                .resource_mut::<ButtonInput<MouseButton>>()
                .press(MouseButton::Left);
            app.update();
            let mut m = app.world_mut().resource_mut::<ButtonInput<MouseButton>>();
            m.release(MouseButton::Left);
            m.clear();
            app.update();
            app.world_mut().entity_mut(w).despawn();
        }
        With::Finger => ocw_ui::input_effect::hold_touch(app, at, 3),
    }
    frames(app, 3);
}

/// *Subscribe* and *Unsubscribe* are the same button, by every device; a
/// double press is one. The ride is first in the list then, with a bell, and
/// marked on the wall.
#[test]
fn subscribe_and_unsubscribe_on_every_device() {
    for via in [Via::Keys, Via::Pad, Via::Touch] {
        let what = format!("{via:?}");
        let dir = temp(&format!("sub-{via:?}"));
        let mut t = test(&dir, 26 * HOUR);
        t.host.rides(vec![
            ride(8, "Evening spin", NOW + 8 * HOUR),
            ride(7, "Tuesday ride", NOW + 26 * HOUR + 15 * MIN),
        ]);
        let mut hand = Driver::new(&mut t.app, via);
        assert!(hand.pick(&mut t.app, "Planned rides"));
        run(&mut t.app, &["planned.ask"]);
        wait(&mut t.app, 1.0);
        assert_eq!(view(&t.app).items[..2], ["Evening spin", "Tuesday ride"]);
        assert!(hand.pick(&mut t.app, "Tuesday ride"));
        wait(&mut t.app, 1.0);
        assert_eq!(
            view(&t.app).items,
            ["Subscribe", "Add to my calendar", "Back"],
            "{what}"
        );
        assert_eq!(second(&t.app, "Subscribe"), "tells you when it opens");
        hand.select(&mut t.app, 0);
        hand.select(&mut t.app, 0);
        assert_eq!(view(&t.app).items[0], "Unsubscribe", "{what}");
        assert!(rides(&t.app).is_subscribed(key_of("7")), "{what}");
        // (The wall is drawn from the frame before or this one.)
        frames(&mut t.app, 1);
        let sheet = |t: &Test| {
            let v = t.app.world().resource::<WorkshopView>();
            v.calendar.clone().expect("the calendar").sheet
        };
        let s = sheet(&t);
        assert_eq!(s.days.iter().filter(|d| d.mine).count(), 1, "{what}");
        hand.back(&mut t.app);
        wait(&mut t.app, 1.0);
        let v = view(&t.app);
        assert_eq!(v.items[..2], ["Tuesday ride", "Evening spin"], "{what}");
        let rows = v.list.as_ref().unwrap();
        let bell = Some(ocw_render::menu::RowIcon::Bell);
        assert_eq!((rows[0].icon == bell, rows[1].icon == bell), (true, false));
        assert!(hand.pick(&mut t.app, "Tuesday ride"));
        wait(&mut t.app, 1.0);
        assert!(hand.pick(&mut t.app, "Unsubscribe"));
        frames(&mut t.app, 2);
        assert_eq!(view(&t.app).items[0], "Subscribe", "{what}");
        assert!(!rides(&t.app).is_subscribed(key_of("7")), "{what}");
        assert!(sheet(&t).days.iter().all(|d| !d.mine), "{what}");
        done(&dir);
    }
}

/// Remembered on this device: after a restart, also without the network, and
/// for each server on its own.
#[test]
fn a_subscription_is_remembered_for_its_server() {
    let dir = temp("sub-kept");
    let t = subscribed(&dir, 26 * HOUR);
    let file = dir.join("no-cache/subscribed-rides.json");
    let text = kept(&file, |t| t.contains("Tuesday ride"));
    drop(t);
    // Another server's stay in the file.
    let mut v: serde_json::Value = serde_json::from_str(&text).unwrap();
    v["https://other.invalid/join.json"] = serde_json::json!([{"id": "4", "title": "Elsewhere", "starts": NOW / 1000 + 9000,
            "room": "ride-4"}]);
    std::fs::write(&file, v.to_string()).unwrap();
    // Offline from the start.
    let mut t = test(&dir, 26 * HOUR);
    t.host.says(Said::Nothing);
    queue(&mut t.app, Action::OpenSub(Sub::PlannedRides));
    wait(&mut t.app, 2.0);
    assert!(rides(&t.app).is_subscribed(key_of("7")));
    assert!(!rides(&t.app).is_subscribed(key_of("4")), "not its server");
    let v = view(&t.app);
    assert!(v.items.iter().any(|i| i == "Tuesday ride"), "{:?}", v.items);
    run(
        &mut t.app,
        &[&format!("planned.subscribe {} off", key_of("7"))],
    );
    let text = kept(&file, |t| !t.contains("Tuesday"));
    assert!(text.contains("Elsewhere"), "{text}");
    done(&dir);
}

/// In the start room: on the list, on another page and in the workshop, one
/// line with one tone; *Join* on every device joins, once.
#[test]
fn the_line_joins_from_anywhere_in_the_room() {
    for (i, by) in ALL.into_iter().enumerate() {
        for place in ["list", "page", "workshop"] {
            let what = format!("{by:?} {place}");
            let dir = temp(&format!("line-room-{i}-{place}"));
            let mut t = subscribed(&dir, 3 * MIN);
            match place {
                "page" => queue(&mut t.app, Action::OpenSub(Sub::Audio)),
                "workshop" => {
                    let mut hand = Driver::new(&mut t.app, Via::Keys);
                    assert!(hand.pick(&mut t.app, "Workshop"));
                    wait(&mut t.app, 2.0);
                    assert_eq!(page(&t.app), None, "in the workshop");
                }
                _ => {}
            }
            wait(&mut t.app, 170.0);
            assert_eq!(line(&t.app), None, "{what}: not open yet");
            t.opens(false);
            let l = comes(&mut t);
            assert_eq!(l.title, "Tuesday ride");
            assert!(
                l.says.starts_with("The room is open, it starts in 1"),
                "{l:?}"
            );
            assert_eq!(l.join.as_deref(), Some("Join"));
            // A press in its first moment was for something else.
            press(&mut t.app, by, true);
            wait(&mut t.app, 1.0);
            assert_eq!((t.joined(), line(&t.app).is_some()), (0, true), "{what}");
            wait(&mut t.app, 30.0);
            assert_eq!(
                (t.joined(), tones(&t.app)),
                (0, 1),
                "{what}: it only says so"
            );
            press(&mut t.app, by, true);
            wait(&mut t.app, 3.0);
            assert_eq!(t.joined(), 1, "{what}");
            assert_eq!(line(&t.app), None, "{what}");
            wait(&mut t.app, 90.0);
            assert_eq!((t.joined(), line(&t.app)), (1, None), "{what}: once");
            assert_eq!(tones(&t.app), 1, "{what}");
            done(&dir);
        }
    }
}

/// In a ride the line ends nothing: the ride goes on under it, the presses
/// for the ride are the ride's, *Join* asks and says what becomes of the
/// ride, *Ride on* rides on, and only the yes joins.
#[test]
fn in_a_ride_it_asks_before_it_joins() {
    for (i, by) in ALL.into_iter().enumerate() {
        let what = format!("{by:?}");
        let dir = temp(&format!("line-ride-{i}"));
        let mut t = subscribed(&dir, 4 * MIN);
        run(&mut t.app, &["ride.switch --route hills"]);
        until(&mut t.app, "the ride", riding);
        t.opens(false);
        wait(&mut t.app, 230.0);
        comes(&mut t);
        wait(&mut t.app, 40.0);
        assert!(riding(t.app.world()), "{what}");
        assert_eq!((t.joined(), page(&t.app)), (0, None), "{what}");
        assert_eq!(tones(&t.app), 1);
        // The ride's own controls: nothing of the line's.
        for k in [
            KeyCode::Enter,
            KeyCode::Space,
            KeyCode::KeyR,
            KeyCode::ArrowLeft,
        ] {
            let mut keys = t.app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
            keys.press(k);
            t.app.update();
            let mut keys = t.app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
            keys.release(k);
            keys.clear();
            frames(&mut t.app, 2);
        }
        ocw_ui::input_effect::hold_touch(&mut t.app, Vec2::new(200.0, 500.0), 5);
        frames(&mut t.app, 5);
        assert_eq!((t.joined(), page(&t.app)), (0, None), "{what}");
        assert!(line(&t.app).is_some(), "{what}");
        // *Join*: the question, and nothing else of the press.
        let autodrive = |t: &Test| {
            let c = t.app.world().resource::<crate::connection::ClientState>();
            c.0.autodrive()
        };
        let before = autodrive(&t);
        press(&mut t.app, by, true);
        assert_eq!(page(&t.app), Some(Page::JoinOpened), "{what}");
        assert_eq!(autodrive(&t), before, "{what}: also a control of the ride");
        assert_eq!(line(&t.app), None, "{what}: its question is there");
        let v = view(&t.app);
        assert_eq!(v.items, ["End this ride and join", "Ride on"]);
        assert_eq!(v.focused, 1, "{what}");
        assert!(
            v.text[0].starts_with("Ride with \"Tuesday ride\"?"),
            "{:?}",
            v.text
        );
        assert!(v.text.len() >= 2, "what becomes of this ride: {:?}", v.text);
        // The second half of a double press: the question has just come.
        point(&mut t.app, MenuPointerEvent::Click(0));
        press(&mut t.app, by, true);
        queue_key(&mut t.app, KeyCode::Enter);
        assert_eq!(page(&t.app), Some(Page::JoinOpened), "{what}");
        assert_eq!(t.joined(), 0, "{what}");
        wait(&mut t.app, 1.0);
        // *Ride on*: the ride goes on, the line is there again.
        point(&mut t.app, MenuPointerEvent::Click(1));
        wait(&mut t.app, 1.0);
        assert!(riding(t.app.world()));
        assert_eq!((t.joined(), page(&t.app)), (0, None), "{what}");
        assert!(line(&t.app).is_some(), "{what}");
        press(&mut t.app, by, true);
        assert_eq!(page(&t.app), Some(Page::JoinOpened), "{what}");
        wait(&mut t.app, 1.0);
        point(&mut t.app, MenuPointerEvent::Click(0));
        wait(&mut t.app, 3.0);
        assert_eq!(t.joined(), 1, "{what}");
        assert_eq!(line(&t.app), None, "{what}");
        done(&dir);
    }
}

/// Put away on every device: not again for this opening.
#[test]
fn put_away_it_does_not_come_again() {
    for (i, by) in ALL.into_iter().enumerate() {
        let what = format!("{by:?}");
        let dir = temp(&format!("line-away-{i}"));
        let mut t = subscribed(&dir, MIN);
        t.opens(false);
        wait(&mut t.app, 58.0);
        comes(&mut t);
        wait(&mut t.app, 1.0);
        press(&mut t.app, by, false);
        assert_eq!(line(&t.app), None, "{what}");
        assert_eq!(page(&t.app), Some(Page::Room), "{what}: the page stays");
        wait(&mut t.app, 200.0);
        assert_eq!((line(&t.app), t.joined()), (None, 0), "{what}");
        assert_eq!(tones(&t.app), 1, "{what}");
        done(&dir);
    }
}

/// The open card of the ride says it itself and joins by itself (stage 8):
/// no line beside it.
#[test]
fn no_line_beside_its_own_open_card() {
    let dir = temp("line-own-card");
    let mut t = subscribed(&dir, 2 * MIN);
    t.open_card();
    wait(&mut t.app, 100.0);
    t.opens(false);
    for _ in 0..400 {
        wait(&mut t.app, 0.25);
        assert_eq!(line(&t.app), None);
    }
    assert_eq!((t.joined(), tones(&t.app)), (1, 0));
    // Stopped by hand there: the card has *Join*, still no line.
    let dir2 = temp("line-own-card-stopped");
    let mut t = subscribed(&dir2, 2 * MIN);
    t.open_card();
    assert_eq!(view(&t.app).items[0], "Do not join");
    queue(&mut t.app, Action::Confirm);
    wait(&mut t.app, 100.0);
    t.opens(false);
    wait(&mut t.app, 90.0);
    assert_eq!(page(&t.app), Some(card()));
    assert_eq!((line(&t.app), t.joined()), (None, 0));
    done(&dir);
    done(&dir2);
}

/// The ride is moved while the rider rides: the reminder follows, and the
/// new time is said where the line stood.
#[test]
fn a_moved_ride_is_said_at_its_new_time() {
    let dir = temp("line-moved");
    let mut t = subscribed(&dir, 12 * MIN);
    run(&mut t.app, &["ride.switch --route hills"]);
    until(&mut t.app, "the ride", riding);
    // Before it opened: later by twenty minutes.
    let opens = NOW + 32 * MIN;
    t.plan(opens);
    wait(&mut t.app, 14.0 * 60.0);
    assert_eq!((line(&t.app), tones(&t.app)), (None, 0), "the old time");
    let to_go = (opens - t.host.now()) as f64 / 1000.0;
    wait(&mut t.app, to_go);
    t.opens(false);
    comes(&mut t);
    // While its line stands.
    let opens = t.host.now() + 40 * MIN;
    t.plan(opens);
    let mut said = String::new();
    for _ in 0..200 {
        wait(&mut t.app, 0.5);
        let l = line(&t.app).expect("the line, or its end");
        if l.join.is_none() {
            said = l.says;
            break;
        }
    }
    assert!(said.starts_with("It has a new time: today 1"), "{said}");
    wait(&mut t.app, 10.0);
    assert_eq!(line(&t.app), None, "read");
    assert!(riding(t.app.world()));
    let to_go = (opens - t.host.now()) as f64 / 1000.0;
    wait(&mut t.app, to_go);
    t.opens(false);
    comes(&mut t);
    wait(&mut t.app, 1.0);
    assert_eq!(tones(&t.app), 2, "a new opening");
    done(&dir);
}

/// The same in the start room, where the list of rides knows it before the
/// room is asked again.
#[test]
fn a_moved_ride_is_said_in_the_start_room() {
    let dir = temp("line-moved-room");
    let mut t = subscribed(&dir, MIN);
    t.opens(false);
    comes(&mut t);
    let opens = t.host.now() + 40 * MIN;
    t.plan(opens);
    run(&mut t.app, &["planned.ask"]);
    hears(&mut t.app, "the end of its line", ASKED_S, |w| {
        let l = &w.resource::<RideLineView>().0;
        l.as_ref().is_none_or(|l| l.join.is_none())
    });
    let l = line(&t.app).expect("it says why it goes");
    assert!(l.says.starts_with("It has a new time: today 1"), "{l:?}");
    for _ in 0..60 {
        wait(&mut t.app, 0.5);
        if let Some(l) = line(&t.app) {
            assert!(l.says.starts_with("It has a new time"), "{l:?}");
        }
    }
    assert_eq!(line(&t.app), None);
    done(&dir);
}

/// Cancelled while the line stands: said there, then the card and the list
/// say it once, and the subscription goes.
#[test]
fn a_cancelled_ride_is_said_once_and_goes() {
    let dir = temp("line-cancelled");
    let mut t = subscribed(&dir, MIN);
    t.opens(false);
    wait(&mut t.app, 58.0);
    comes(&mut t);
    let why = "This ride was cancelled by the organiser.";
    t.host.says(Said::Over("cancelled", Some(why)));
    t.host.rides(Vec::new());
    t.rooms.now(info(&[]));
    hears(&mut t.app, "the end of its line", ASKED_S, |w| {
        let l = &w.resource::<RideLineView>().0;
        l.as_ref()
            .is_some_and(|l| l.says == "This ride is cancelled." && l.join.is_none())
    });
    wait(&mut t.app, 10.0);
    assert_eq!((line(&t.app), t.joined()), (None, 0));
    let list = second(&t.app, "Planned rides");
    assert_eq!(list, "a ride of yours is off");
    queue(&mut t.app, Action::OpenSub(Sub::PlannedRides));
    wait(&mut t.app, 2.0);
    assert_eq!(view(&t.app).items[0], "Tuesday ride");
    assert_eq!(second(&t.app, "Tuesday ride"), "cancelled");
    t.open_card();
    assert_eq!(view(&t.app).status, why);
    assert_eq!(second(&t.app, "Unsubscribe"), "nothing to wait for");
    queue(&mut t.app, Action::Show(Page::Room));
    wait(&mut t.app, 1.0);
    assert!(!rides(&t.app).is_subscribed(key_of("7")));
    queue(&mut t.app, Action::OpenSub(Sub::PlannedRides));
    wait(&mut t.app, 2.0);
    assert!(!view(&t.app).items.iter().any(|i| i == "Tuesday ride"));
    done(&dir);
}

/// Answers that are lost while the line stands – no network, or no word at
/// all – leave the line, and the server is asked again: the rider is told of
/// the end by the next answer that comes.
#[test]
fn a_lost_answer_is_asked_for_again() {
    // (A question without a word is given up after a while.)
    for (lost, more_s) in [(Said::Nothing, 0.0), (Said::Silent, 9.0)] {
        let dir = temp(&format!("line-lost-{more_s}"));
        let mut t = subscribed(&dir, MIN);
        t.opens(false);
        comes(&mut t);
        let before = t.host.asked().len();
        t.host.says(lost);
        wait(&mut t.app, ASKED_S);
        assert!(t.host.asked().len() > before, "asked in vain");
        assert!(line(&t.app).is_some_and(|l| l.join.is_some()));
        t.host.says(Said::Over("cancelled", None));
        hears(&mut t.app, "its end", ASKED_S + more_s, |w| {
            let l = &w.resource::<RideLineView>().0;
            l.as_ref()
                .is_some_and(|l| l.says == "This ride is cancelled." && l.join.is_none())
        });
        done(&dir);
    }
}

/// It has left the list of planned rides: said there and on its card, once.
#[test]
fn a_ride_that_is_gone_is_said_once() {
    let dir = temp("line-gone");
    let mut t = subscribed(&dir, 26 * HOUR);
    t.host.rides(vec![ride(8, "Evening spin", NOW + 8 * HOUR)]);
    t.host.says(Said::NoSuchRoom);
    queue(&mut t.app, Action::OpenSub(Sub::PlannedRides));
    wait(&mut t.app, 45.0);
    assert_eq!(view(&t.app).items[..2], ["Tuesday ride", "Evening spin"]);
    assert_eq!(second(&t.app, "Tuesday ride"), "no longer planned");
    let row = view(&t.app).list.unwrap()[0].clone();
    assert!(row.grey);
    t.open_card();
    assert_eq!(view(&t.app).status, "This ride is no longer planned.");
    wait(&mut t.app, 40.0);
    queue(&mut t.app, Action::Show(Page::Room));
    wait(&mut t.app, 1.0);
    assert!(!rides(&t.app).is_subscribed(key_of("7")));
    assert_eq!(line(&t.app), None);
    done(&dir);
}

/// A full room: said, without *Join* and once; the line goes by itself.
#[test]
fn a_full_room_is_said_without_join() {
    let dir = temp("line-full");
    let mut t = subscribed(&dir, MIN);
    t.opens(true);
    let l = comes(&mut t);
    assert_eq!(
        (l.says.as_str(), l.join),
        ("Its room is open, but full.", None)
    );
    for by in ALL {
        press(&mut t.app, by, true);
    }
    wait(&mut t.app, 10.0);
    assert_eq!((line(&t.app), t.joined()), (None, 0));
    wait(&mut t.app, 200.0);
    assert_eq!((line(&t.app), tones(&t.app)), (None, 0));
    done(&dir);
    // It fills up while the line stands.
    let dir = temp("line-fills");
    let mut t = subscribed(&dir, MIN);
    t.opens(false);
    wait(&mut t.app, 58.0);
    comes(&mut t);
    t.opens(true);
    hears(&mut t.app, "full", ASKED_S, |w| {
        let l = &w.resource::<RideLineView>().0;
        l.as_ref()
            .is_some_and(|l| l.says == "Its room is full now." && l.join.is_none())
    });
    done(&dir);
}

/// The computer slept through the opening: the ride has started, while
/// joining it still makes sense, and not a word later.
#[test]
fn a_computer_that_slept_says_it_has_started() {
    for (late, says) in [(6, true), (11, false)] {
        let dir = temp(&format!("line-slept-{late}"));
        let mut t = subscribed(&dir, 60 * MIN);
        wait(&mut t.app, 10.0);
        t.opens(false);
        t.host.0.lock().unwrap().now += 75 * MIN + late * MIN - 10_000;
        wait(&mut t.app, 8.0);
        match line(&t.app) {
            Some(l) => {
                assert!(says, "{late} min: {l:?}");
                assert!(l.says.starts_with("The ride has started "), "{l:?}");
                assert!(l.join.is_some());
                // It goes when joining makes no sense any more.
                wait(&mut t.app, 5.0 * 60.0);
                assert_eq!(line(&t.app), None);
            }
            None => assert!(!says, "{late} min"),
        }
        assert_eq!(t.joined(), 0);
        done(&dir);
    }
}

/// In a ride the server is asked for the subscribed ride alone and rarely,
/// never as somebody who waits; without a subscription, or with the messages
/// off, not at all.
#[test]
fn in_a_ride_the_server_is_asked_rarely() {
    for (sub, on) in [(true, true), (true, false), (false, true)] {
        let what = format!("subscribed {sub}, messages {on}");
        let dir = temp(&format!("line-asked-{sub}-{on}"));
        let mut t = if sub {
            subscribed(&dir, 40 * MIN)
        } else {
            test(&dir, 40 * MIN)
        };
        if !on {
            run(&mut t.app, &["set display.ride_messages off"]);
        }
        run(&mut t.app, &["ride.switch --route hills"]);
        until(&mut t.app, "the ride", riding);
        let rooms = t.rooms.asked();
        let before = t.host.asked().len();
        wait(&mut t.app, 35.0 * 60.0);
        let asked = t.host.asked()[before..].to_vec();
        assert!(asked.iter().all(|(_, u)| u == ROOM), "{what}: {asked:?}");
        if sub && on {
            assert!((2..=5).contains(&asked.len()), "{what}: {asked:?}");
        } else {
            assert_eq!(asked.len(), 0, "{what}");
        }
        t.opens(false);
        wait(&mut t.app, 6.0 * 60.0);
        assert_eq!(line(&t.app).is_some(), sub && on, "{what}");
        assert_eq!(t.rooms.asked(), rooms, "{what}: the list of rooms");
        done(&dir);
    }
}

/// A computer whose clock is hours off is told of the opening when it is.
#[test]
fn the_line_comes_by_the_servers_clock() {
    let dir = temp("line-clock");
    let mut t = subscribed(&dir, 5 * MIN);
    t.app.world_mut().resource_mut::<Wrong>().0 = -3 * HOUR;
    wait(&mut t.app, 280.0);
    assert_eq!(line(&t.app), None);
    t.opens(false);
    let l = comes(&mut t);
    assert!(
        l.says.starts_with("The room is open, it starts in 1"),
        "{l:?}"
    );
    done(&dir);
}

/// The workshop opened over a ride: the question comes over it, and *Ride on*
/// leaves the rider there.
#[test]
fn the_question_over_the_rides_workshop() {
    let dir = temp("line-ride-workshop");
    let mut t = subscribed(&dir, 2 * MIN);
    run(&mut t.app, &["ride.switch --route hills"]);
    until(&mut t.app, "the ride", riding);
    run(&mut t.app, &["workshop open"]);
    let open = |t: &Test| t.app.world().resource::<WorkshopState>().scene.is_some();
    wait(&mut t.app, 1.0);
    assert!(open(&t));
    t.opens(false);
    wait(&mut t.app, 115.0);
    comes(&mut t);
    wait(&mut t.app, 1.0);
    press(&mut t.app, With::Pad, true);
    assert_eq!(page(&t.app), Some(Page::JoinOpened));
    let keep = t.app.world().resource::<MenuState>().menu.focus();
    assert_eq!(keep, 1);
    wait(&mut t.app, 1.0);
    point(&mut t.app, MenuPointerEvent::Click(1));
    wait(&mut t.app, 1.0);
    assert!(open(&t) && riding(t.app.world()) && t.joined() == 0);
    done(&dir);
}

/// One press on a key of the menu or the ride.
fn queue_key(app: &mut App, k: KeyCode) {
    let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
    keys.press(k);
    app.update();
    let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
    keys.release(k);
    keys.clear();
    frames(app, 2);
}

/// Put away, then moved: the new opening is a new one, with its line and its
/// tone, in the start room and in a ride.
#[test]
fn a_ride_that_is_moved_after_not_now_has_a_new_line() {
    for ride in [false, true] {
        let dir = temp(&format!("line-away-moved-{ride}"));
        let mut t = subscribed(&dir, 3 * MIN);
        if ride {
            run(&mut t.app, &["ride.switch --route hills"]);
            until(&mut t.app, "the ride", riding);
        }
        t.opens(false);
        wait(&mut t.app, 170.0);
        comes(&mut t);
        wait(&mut t.app, 1.0);
        press(&mut t.app, With::Key, false);
        wait(&mut t.app, 100.0);
        assert_eq!(line(&t.app), None, "in a ride {ride}");
        let opens = t.host.now() + 40 * MIN;
        t.plan(opens);
        t.rooms.now(info(&[]));
        let to_go = (opens - t.host.now()) as f64 / 1000.0;
        for _ in 0..(to_go / 10.0) as usize {
            wait(&mut t.app, 10.0);
            assert_eq!(line(&t.app), None, "in a ride {ride}: before it opens");
        }
        t.opens(false);
        comes(&mut t);
        wait(&mut t.app, 1.0);
        assert_eq!((tones(&t.app), t.joined()), (2, 0), "in a ride {ride}");
        done(&dir);
    }
}

/// *Not now* holds over a restart of the app while the room is open.
#[test]
fn put_away_also_after_a_restart() {
    for away in [true, false] {
        let dir = temp(&format!("line-away-restart-{away}"));
        let mut t = subscribed(&dir, MIN);
        t.opens(false);
        comes(&mut t);
        wait(&mut t.app, 1.0);
        press(&mut t.app, With::Key, false);
        let file = dir.join("no-cache/subscribed-rides.json");
        let text = kept(&file, |t| t.contains("\"away\":true"));
        drop(t);
        // The next start is two minutes later: the test's clock begins anew.
        let mut v: serde_json::Value = serde_json::from_str(&text).unwrap();
        for s in v.as_object_mut().unwrap().values_mut() {
            assert_eq!(s[0]["away"], true);
            s[0]["away"] = away.into();
            s[0]["starts"] = (s[0]["starts"].as_i64().unwrap() - 120).into();
            s[0]["opens"] = serde_json::Value::Null;
        }
        std::fs::write(&file, v.to_string()).unwrap();
        let mut t = test(&dir, -MIN);
        t.opens(false);
        wait(&mut t.app, 60.0);
        assert!(rides(&t.app).is_subscribed(key_of("7")));
        assert_eq!(line(&t.app).is_none(), away);
        assert_eq!(tones(&t.app), u32::from(!away));
        done(&dir);
    }
}

/// While the window has no free place for it the line waits: its tone, and
/// the seconds of its end, begin when it is seen.
#[test]
fn without_a_place_it_waits() {
    let dir = temp("line-no-place");
    let mut t = subscribed(&dir, MIN);
    t.app.world_mut().resource_mut::<Place>().none = true;
    t.opens(false);
    comes(&mut t);
    wait(&mut t.app, 20.0);
    press(&mut t.app, With::Key, true);
    assert_eq!((tones(&t.app), t.joined()), (0, 0), "not seen");
    t.app.world_mut().resource_mut::<Place>().none = false;
    wait(&mut t.app, 2.0);
    assert_eq!(tones(&t.app), 1);
    // It is cancelled while there is no place again.
    t.app.world_mut().resource_mut::<Place>().none = true;
    t.host.says(Said::Over("cancelled", None));
    t.host.rides(Vec::new());
    t.rooms.now(info(&[]));
    wait(&mut t.app, 200.0);
    t.app.world_mut().resource_mut::<Place>().none = false;
    wait(&mut t.app, 5.0);
    let l = line(&t.app).expect("its end is said when it is seen");
    assert_eq!(l.says, "This ride is cancelled.");
    wait(&mut t.app, 5.0);
    assert_eq!(line(&t.app), None, "read");
    done(&dir);
}

/// The line has moved, or is another ride's now: a press meant for what was
/// there does nothing.
#[test]
fn a_press_for_the_line_before_does_nothing() {
    for by in [With::Key, With::Pad, With::Mouse, With::Finger] {
        let dir = temp(&format!("line-moves-{by:?}"));
        let mut t = subscribed(&dir, MIN);
        t.opens(false);
        comes(&mut t);
        wait(&mut t.app, 5.0);
        t.app.world_mut().resource_mut::<Place>().lower = 300.0;
        t.app.update();
        press(&mut t.app, by, true);
        wait(&mut t.app, 1.0);
        assert_eq!((t.joined(), line(&t.app).is_some()), (0, true), "{by:?}");
        press(&mut t.app, by, true);
        wait(&mut t.app, 3.0);
        assert_eq!(t.joined(), 1, "{by:?}");
        done(&dir);
    }
    // Two rides' rooms are open: in the frame of the press the first one's
    // line goes, the other's comes.
    let dir = temp("line-other-ride");
    let mut t = subscribed(&dir, MIN);
    let list = vec![
        ride(7, "Tuesday ride", NOW + 16 * MIN),
        ride(8, "Evening spin", NOW + 17 * MIN),
    ];
    t.host.rides(list);
    run(&mut t.app, &["planned.ask"]);
    wait(&mut t.app, 1.0);
    let (first, other) = (key_of("7"), key_of("8"));
    run(&mut t.app, &[&format!("planned.subscribe {other} on")]);
    t.opens(false);
    assert_eq!(comes(&mut t).title, "Tuesday ride");
    let model = |t: &mut Test, f: &dyn Fn(&mut ocw_client::menu::planned::Planned)| {
        f(&mut t.app.world_mut().resource_mut::<ServerRides>().0)
    };
    model(&mut t, &|p| {
        p.room_said(other, &ocw_client::room_wait::Reply::Open, false)
    });
    wait(&mut t.app, 1.0);
    assert_eq!(line(&t.app).unwrap().title, "Tuesday ride", "it stays");
    model(&mut t, &|p| p.put_away(first));
    press(&mut t.app, With::Key, true);
    assert_eq!(line(&t.app).unwrap().title, "Evening spin");
    wait(&mut t.app, 1.0);
    assert_eq!(t.joined(), 0);
    done(&dir);
}

/// Its keys are typed letters, console keys or a new binding first.
#[test]
fn its_keys_wait_for_the_console_and_a_text() {
    use ocw_render::console::ConsoleState;
    let dir = temp("line-typing");
    let mut t = subscribed(&dir, MIN);
    t.opens(false);
    comes(&mut t);
    wait(&mut t.app, 1.0);
    let both = |t: &mut Test, what: &str| {
        for join in [true, false] {
            press(&mut t.app, With::Key, join);
            wait(&mut t.app, 1.0);
            let got = (t.joined(), line(&t.app).is_some());
            assert_eq!(got, (0, true), "{what} {join}");
        }
    };
    let console = |t: &mut Test, open| {
        let mut c = t.app.world_mut().resource_mut::<ConsoleState>();
        c.set_open(open);
    };
    console(&mut t, true);
    both(&mut t, "console");
    console(&mut t, false);
    let typing = |t: &mut Test, f| {
        let mut j = t.app.world_mut().resource_mut::<ocw_ui::join::JoinUi>();
        j.info.typing = f;
    };
    typing(&mut t, Some(ocw_client::menu::join::Field::Link));
    both(&mut t, "a text");
    typing(&mut t, None);
    use ocw_ui::bindings::BindCapture;
    let mic = Some(ocw_client::bindings::Action::MuteMic);
    t.app.world_mut().resource_mut::<BindCapture>().0 = mic;
    // (*Not now*: the page that binds takes no *Join* anyway.)
    press(&mut t.app, With::Key, false);
    assert!(line(&t.app).is_some(), "binding");
    done(&dir);
}

/// Select + A for the line is neither the microphone nor the ride's, also
/// when the line has just turned into its end; Select alone still is.
#[test]
fn its_pad_buttons_are_no_others() {
    let dir = temp("line-pad");
    let mut t = subscribed(&dir, 2 * MIN);
    run(&mut t.app, &["ride.switch --route hills"]);
    until(&mut t.app, "the ride", riding);
    t.opens(false);
    wait(&mut t.app, 110.0);
    comes(&mut t);
    wait(&mut t.app, 1.0);
    let state = |t: &Test| {
        let w = t.app.world();
        let log = w.resource::<ocw_render::console::ConsoleState>().log();
        let mic = log.iter().filter(|l| l.contains("voice.mute-mic")).count();
        let c = w.resource::<crate::connection::ClientState>();
        (mic, c.0.autodrive())
    };
    let before = state(&t);
    press(&mut t.app, With::Pad, true);
    assert_eq!(page(&t.app), Some(Page::JoinOpened));
    wait(&mut t.app, 1.0);
    point(&mut t.app, MenuPointerEvent::Click(1));
    wait(&mut t.app, 1.0);
    assert_eq!(state(&t), before);
    t.host.says(Said::Over("cancelled", None));
    hears(&mut t.app, "its end", ASKED_S, |w| {
        let l = &w.resource::<RideLineView>().0;
        l.as_ref().is_some_and(|l| l.join.is_none())
    });
    press(&mut t.app, With::Pad, true);
    assert_eq!((state(&t), page(&t.app)), (before, None), "at its end");
    // Select alone is the microphone's.
    let pad = t.app.world_mut().spawn(Gamepad::default()).id();
    for down in [true, false] {
        let mut g = t.app.world_mut().get_mut::<Gamepad>(pad).unwrap();
        if down {
            g.digital_mut().press(GamepadButton::Select);
        } else {
            g.digital_mut().release(GamepadButton::Select);
        }
        t.app.update();
        let mut g = t.app.world_mut().get_mut::<Gamepad>(pad).unwrap();
        g.digital_mut().clear();
    }
    frames(&mut t.app, 3);
    assert!(state(&t).0 > before.0, "the microphone");
    done(&dir);
}

/// A click on the line is not one on what lies under it.
#[test]
fn a_click_on_it_is_the_lines_alone() {
    #[derive(Resource, Default)]
    struct Clicks(usize);
    let dir = temp("line-click");
    let mut t = subscribed(&dir, MIN);
    t.app.init_resource::<Clicks>().add_systems(
        Update,
        |b: Res<ButtonInput<MouseButton>>, mut n: ResMut<Clicks>| {
            n.0 += usize::from(b.just_pressed(MouseButton::Left));
        },
    );
    let clicks = |t: &Test| t.app.world().resource::<Clicks>().0;
    press(&mut t.app, With::Mouse, false);
    assert_eq!(clicks(&t), 1, "no line there yet");
    t.opens(false);
    comes(&mut t);
    // In its first moment too.
    press(&mut t.app, With::Mouse, true);
    wait(&mut t.app, 1.0);
    press(&mut t.app, With::Mouse, false);
    assert_eq!((clicks(&t), line(&t.app)), (1, None));
    done(&dir);
}

/// Nothing comes over a ride that is being joined, nor under the cover of a
/// start.
#[test]
fn no_line_while_a_ride_is_on_its_way() {
    use ocw_ui::rooms::RoomsSource;
    use ocw_ui::start_cover::{CoverFor, StartCover};
    let dir = temp("line-joining");
    let mut t = subscribed(&dir, 2 * MIN);
    t.app.world_mut().resource_mut::<RoomsSource>().joined = |_| None;
    run(&mut t.app, &["ride.switch --route hills"]);
    until(&mut t.app, "the ride", riding);
    t.opens(false);
    wait(&mut t.app, 110.0);
    comes(&mut t);
    let w = t.app.world_mut();
    w.insert_resource(StartCover::new(CoverFor::Ride));
    t.app.update();
    assert_eq!(line(&t.app), None, "under the cover");
    t.app.world_mut().remove_resource::<StartCover>();
    frames(&mut t.app, 2);
    assert!(line(&t.app).is_some());
    run(&mut t.app, &["room.join main"]);
    assert_eq!(line(&t.app), None, "another room is being joined");
    done(&dir);
}

/// Out of a ride the rider hosts: it ends in the start room, its server
/// closes, and the app joins from there, once.
#[test]
fn a_hosted_ride_ends_before_it_joins() {
    use crate::ride::host::Hosting;
    let dir = temp("line-hosting");
    let mut t = subscribed(&dir, 3 * MIN);
    let port = crate::there_and_back_tests::free_port();
    let start = format!("host start --port {port} --upnp off --voice off");
    run(
        &mut t.app,
        &["host.plan world 0", "host.plan route loop", &start],
    );
    until(&mut t.app, "hosting", |w| {
        w.contains_resource::<Hosting>() && riding(w)
    });
    t.opens(false);
    wait(&mut t.app, 170.0);
    comes(&mut t);
    wait(&mut t.app, 1.0);
    press(&mut t.app, With::Key, true);
    assert_eq!(page(&t.app), Some(Page::JoinOpened));
    wait(&mut t.app, 1.0);
    assert_eq!(t.joined(), 0);
    assert!(t.app.world().contains_resource::<Hosting>());
    point(&mut t.app, MenuPointerEvent::Click(0));
    for _ in 0..400 {
        if t.joined() > 0 {
            break;
        }
        frames(&mut t.app, 1);
    }
    assert_eq!(t.joined(), 1);
    assert!(!t.app.world().contains_resource::<Hosting>());
    assert!(ocw_ui::room::in_room(t.app.world()), "it ended there");
    wait(&mut t.app, 30.0);
    assert_eq!(t.joined(), 1, "once");
    done(&dir);
}

/// One list without the ride may be a server that has just started: the
/// subscription stays, and the next list has it again.
#[test]
fn one_list_without_it_is_not_believed() {
    let dir = temp("sub-one-list");
    let mut t = subscribed(&dir, 26 * HOUR);
    let mine = ride(7, "Tuesday ride", NOW + 26 * HOUR + 15 * MIN);
    let other = ride(8, "Evening spin", NOW + 8 * HOUR);
    t.host.rides(vec![other.clone()]);
    // (Long enough that the page asks as it opens, once.)
    wait(&mut t.app, 6.0);
    queue(&mut t.app, Action::OpenSub(Sub::PlannedRides));
    wait(&mut t.app, 1.0);
    assert_eq!(second(&t.app, "Tuesday ride"), "no longer planned");
    queue(&mut t.app, Action::Show(Page::Room));
    wait(&mut t.app, 1.0);
    assert!(rides(&t.app).is_subscribed(key_of("7")), "one list");
    t.host.rides(vec![mine, other]);
    queue(&mut t.app, Action::OpenSub(Sub::PlannedRides));
    run(&mut t.app, &["planned.ask"]);
    wait(&mut t.app, 1.0);
    assert_ne!(second(&t.app, "Tuesday ride"), "no longer planned");
    // Subscribed to is first here; what is next is said by the time.
    assert_eq!(view(&t.app).items[0], "Tuesday ride");
    queue(&mut t.app, Action::Show(Page::Room));
    assert_eq!(second(&t.app, "Planned rides"), "next: today 18:00");
    done(&dir);
}

/// Two apps on one computer: what the other one has kept stays.
#[test]
fn another_apps_subscriptions_stay() {
    let dir = temp("sub-two-apps");
    let mut t = subscribed(&dir, 26 * HOUR);
    let file = dir.join("no-cache/subscribed-rides.json");
    let until_kept = |yes: bool| {
        let text = kept(&file, |t| t.contains("Tuesday ride") == yes);
        serde_json::from_str::<serde_json::Value>(&text).unwrap()
    };
    let mut v = until_kept(true);
    for s in v.as_object_mut().unwrap().values_mut() {
        s.as_array_mut().unwrap().push(serde_json::json!({
            "id": "4", "title": "Morning climb", "starts": NOW / 1000 + 9000, "room": "ride-4"
        }));
    }
    std::fs::write(&file, v.to_string()).unwrap();
    let off = format!("planned.subscribe {} off", key_of("7"));
    run(&mut t.app, &[&off]);
    let text = until_kept(false).to_string();
    assert!(text.contains("Morning climb"), "{text}");
    done(&dir);
}
