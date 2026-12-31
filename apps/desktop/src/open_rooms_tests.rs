//! The start room's *Open rooms* (spec 3.2.8 stage 5) as the rider meets
//! it: the board on the wall, the page and a room's card by every device,
//! the server's lists asked for in time, *Join* and why it did not work.
//! Headless, with the desktop's plugins and a server from memory.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use ocw_client::menu::model::{Action, Page};
use ocw_client::menu::pages::Page as Sub;
use ocw_render::menu::{MenuPointer, MenuPointerEvent, MenuView};
use ocw_render::room_board::BoardView;
use ocw_render::workshop::WorkshopView;
use ocw_ui::menu::MenuState;
use ocw_ui::menu_walk::{Driver, Via};
use ocw_ui::rooms::{RoomsSource, TextInbox};
use ocw_ui::workshop::WorkshopState;
use ocw_ui::workshop::camera::{Shot, View};

use crate::room_list_tests::{frames, page, riding, to_the_list, until, view};
use crate::room_tests::{no_ride, run};
use crate::walk_tests::{app_built, app_with, temp};

pub(crate) const URL: &str = "https://rooms.invalid/join.json";

/// What the server from memory does.
#[derive(Clone)]
pub(crate) enum Answer {
    Info(String),
    Status(u16),
    Said(u16, String),
    Refused,
    /// It takes the question and says nothing.
    Silent,
}

/// What it does now, the questions so far, and where the last one's answer
/// goes.
type State = (Answer, Vec<String>, Option<TextInbox>);

#[derive(Clone)]
pub(crate) struct Server(Arc<Mutex<State>>);

impl Server {
    pub(crate) fn now(&self, a: Answer) {
        self.0.lock().unwrap().0 = a;
    }
    pub(crate) fn asked(&self) -> usize {
        self.0.lock().unwrap().1.len()
    }
    /// The addresses asked so far.
    pub(crate) fn urls(&self) -> Vec<String> {
        self.0.lock().unwrap().1.clone()
    }
    /// The last question is answered after all.
    fn answers_late(&self, a: Answer) {
        let Answer::Info(t) = a else { panic!() };
        let inbox = self.0.lock().unwrap().2.clone().expect("asked");
        *inbox.lock().unwrap() = Some(Ok((200, t)));
    }
}

/// The app's rooms come from a server from memory (the app's own join).
pub(crate) fn serve(app: &mut App, answer: Answer) -> Server {
    let server = Server(Arc::new(Mutex::new((answer, Vec::new(), None))));
    let s = server.clone();
    let mut source = app.world().resource::<RoomsSource>().clone();
    let off = |w: &World| {
        w.resource::<ocw_ui::settings::UserSettings>()
            .value("net.public_server")
            .to_string()
            == "off"
    };
    source.url = Arc::new(move |w| (!off(w)).then(|| URL.into()));
    source.fetch = Arc::new(move |url, inbox| {
        let mut g = s.0.lock().unwrap();
        g.1.push(url);
        g.2 = Some(inbox.clone());
        *inbox.lock().unwrap() = match &g.0 {
            Answer::Info(t) => Some(Ok((200, t.clone()))),
            Answer::Status(n) => Some(Ok((*n, String::new()))),
            Answer::Said(n, t) => Some(Ok((*n, t.clone()))),
            Answer::Refused => Some(Err("connection refused".into())),
            Answer::Silent => None,
        };
    });
    app.insert_resource(source);
    server
}

pub(crate) fn room(id: &str, title: &str, riders: usize, full: bool) -> serde_json::Value {
    serde_json::json!({"id": id, "title": title, "state": "open", "riders": riders,
        "full": full, "any_start": true,
        "start": {"lat": 47.14, "lon": 9.52, "name": "Vaduz"}})
}

pub(crate) fn info(rooms: &[serde_json::Value]) -> Answer {
    Answer::Info(
        serde_json::json!({
            "webtransport": "https://203.0.113.7:47801",
            "cert_hashes": ["ab".repeat(32)],
            "any_start": true,
            "rooms": rooms,
        })
        .to_string(),
    )
}

fn three() -> Answer {
    info(&[
        room("solo", "Solo spin", 1, false),
        room("tuesday", "Tuesday ride", 3, false),
        room("packed", "Packed house", 40, true),
    ])
}

fn board(app: &App) -> BoardView {
    let v = app.world().resource::<WorkshopView>();
    v.board.clone().expect("the board on the wall")
}

pub(crate) fn camera(app: &App) -> Option<View> {
    let s = app.world().resource::<WorkshopState>();
    s.scene.as_ref().map(|w| w.view())
}

/// Lets `s` seconds pass, a quarter of one per frame.
pub(crate) fn wait(app: &mut App, s: f64) {
    let step = |ms| TimeUpdateStrategy::ManualDuration(Duration::from_millis(ms));
    app.insert_resource(step(250));
    frames(app, (s * 4.0) as usize);
    app.insert_resource(step(20));
}

fn open_page(app: &mut App) {
    app.world_mut()
        .resource_mut::<MenuState>()
        .queue(Action::OpenSub(Sub::OpenRooms));
    frames(app, 4);
    assert_eq!(page(app), Some(Page::Sub(Sub::OpenRooms)));
}

pub(crate) fn point(app: &mut App, e: MenuPointerEvent) {
    app.world_mut().resource_mut::<MenuPointer>().0.push(e);
    frames(app, 3);
}

/// By keys, gamepad and touch: from the list to a room's card and back to
/// its row, on the board's side of the wall; the full room has no *Join*;
/// the last rows are the link and hosting.
#[test]
fn the_page_and_a_card_on_every_device() {
    for via in [Via::Keys, Via::Pad, Via::Touch] {
        let dir = temp(&format!("rooms-devices-{via:?}"));
        let mut app = app_with(&dir, &["--start-room"]);
        serve(&mut app, three());
        to_the_list(&mut app);
        let v = view(&app);
        let row = v.items.iter().position(|i| i == "Open rooms").unwrap();
        let second = &v.list.as_ref().unwrap()[row].second;
        assert_eq!(second, "4 rooms, 44 riders");
        let mut hand = Driver::new(&mut app, via);
        assert!(hand.pick(&mut app, "Open rooms"));
        frames(&mut app, 2);
        let v = view(&app);
        // (A finger's rows on a turned phone take several pages.)
        let m = &app.world().resource::<MenuState>().menu;
        let rows: Vec<_> = m.all_rows().iter().map(|r| r.label.clone()).collect();
        assert_eq!(
            rows,
            [
                "Tuesday ride",
                "Solo spin",
                "Public ride",
                "Packed house",
                "Join with a link",
                "Host a ride"
            ],
            "{via:?}"
        );
        assert!(v.status.starts_with("Updated "), "{}", v.status);
        let grey = |v: &MenuView| v.list.iter().flatten().map(|r| r.grey).collect::<Vec<_>>();
        if via != Via::Touch {
            assert_eq!(grey(&v), [false, false, false, true, false, false, false]);
        }
        assert_eq!(camera(&app), Some(View::Rooms));
        // Beside the list the card of the row with the focus.
        assert_eq!(v.companion.as_ref().unwrap().title, "Tuesday ride");
        assert!(hand.pick(&mut app, "Solo spin"), "{via:?}");
        frames(&mut app, 2);
        let v = view(&app);
        assert_eq!(
            (v.title.as_str(), &v.items),
            ("Solo spin", &vec!["Join".into(), "Back".into()])
        );
        assert!(v.text[0].ends_with("Vaduz"), "{:?}", v.text);
        let list = v.companion.unwrap();
        assert!(list.left && list.rows[1].current, "{list:?}");
        hand.back(&mut app);
        frames(&mut app, 2);
        assert_eq!(page(&app), Some(Page::Sub(Sub::OpenRooms)));
        let v = view(&app);
        assert_eq!(v.items[v.focused], "Solo spin", "{via:?}");
        // The full one: its card, without *Join*.
        assert!(hand.pick(&mut app, "Packed house"));
        frames(&mut app, 2);
        let v = view(&app);
        assert_eq!(
            (v.items, v.status.as_str()),
            (vec!["Back".into()], "This room is full.")
        );
        hand.back(&mut app);
        assert!(hand.pick(&mut app, "Join with a link"));
        frames(&mut app, 2);
        assert_eq!(page(&app), Some(Page::Sub(Sub::Join)));
        hand.back(&mut app);
        assert!(hand.pick(&mut app, "Host a ride"));
        frames(&mut app, 2);
        assert_eq!(page(&app), Some(Page::Sub(Sub::HostWorld)));
        hand.back(&mut app);
        frames(&mut app, 2);
        hand.back(&mut app);
        frames(&mut app, 2);
        assert_eq!(page(&app), Some(Page::Room), "{via:?}");
        assert_eq!(camera(&app), Some(View::Home));
        no_ride(&app);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Fourteen rooms, names of any kind: the pages turn, every one of them and
/// every card is whole in the window, by touch too.
#[test]
fn many_rooms_with_any_name_fit_every_window() {
    use ocw_render::menu::{PANEL_MAX_VH, page_height_vh};
    let dir = temp("rooms-many");
    let mut app = app_with(&dir, &["--start-room"]);
    let long = "The longest name anybody ever gave to a ride";
    let rooms: Vec<_> = (0..13)
        .map(|i| {
            let mut r = room(&format!("r{i}"), &format!("{i} {long}"), 100 - i, i > 9);
            r["start"]["name"] = long.into();
            r["route"] = long.into();
            r
        })
        .collect();
    serve(&mut app, info(&rooms));
    to_the_list(&mut app);
    let fits = |app: &App| {
        let v = view(app);
        for aspect in [4.0 / 3.0, 16.0 / 9.0, 32.0 / 9.0] {
            let h = page_height_vh(&v, aspect, v.text.len());
            assert!(h <= PANEL_MAX_VH, "{} {aspect}: {h} vh", v.title);
        }
    };
    let mut hand = Driver::new(&mut app, Via::Touch);
    let mut seen = 0;
    for i in 0..13 {
        open_page(&mut app);
        fits(&app);
        let name = format!("{i} The longest name");
        let mut turns = 0;
        let at = loop {
            let v = view(&app);
            assert!(v.items.len() <= 7, "{:?}", v.items);
            fits(&app);
            if let Some(at) = v.items.iter().position(|l| l.starts_with(&name)) {
                break at;
            }
            let next = v.items.iter().position(|l| l.starts_with("Next"));
            assert!(hand.select(&mut app, next.expect("one more page")));
            frames(&mut app, 2);
            turns += 1;
            assert!(turns < 10);
        };
        assert!(hand.select(&mut app, at));
        frames(&mut app, 2);
        fits(&app);
        assert!(view(&app).title.starts_with(&name));
        seen += 1;
        app.world_mut()
            .resource_mut::<MenuState>()
            .queue(Action::Show(Page::Room));
        frames(&mut app, 2);
    }
    assert_eq!(seen, 13);
    assert_eq!(board(&app).board.lines().last().unwrap(), "+10 more");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The board shows the rooms before its page was ever open; it lights up
/// with its row, and a click or tap on it is one on the row. A click on a
/// row of the list beside a card opens that room.
#[test]
fn the_board_is_the_row() {
    let dir = temp("rooms-board");
    let mut app = app_with(&dir, &["--start-room"]);
    serve(&mut app, three());
    to_the_list(&mut app);
    let b = board(&app);
    assert_eq!(b.board.lines()[1], "Tuesday ride 3");
    assert!(!b.focused);
    // The still camera: where the board is in the window, right of the list.
    wait(&mut app, 2.0);
    let v = view(&app);
    let on_wall = |v: &MenuView| {
        let t = v.things.iter().find(|t| v.items[t.item] == "Open rooms");
        *t.expect("the board is pressed as its row")
    };
    let t = on_wall(&v);
    assert!(t.rect[0] > 0.3 && t.rect[2] < 1.0, "{t:?}");
    app.world_mut()
        .resource_mut::<MenuState>()
        .queue(Action::Hover(t.item));
    frames(&mut app, 3);
    assert!(board(&app).focused);
    point(&mut app, MenuPointerEvent::Click(t.item));
    assert_eq!(page(&app), Some(Page::Sub(Sub::OpenRooms)));
    assert!(!board(&app).focused);
    assert!(view(&app).things.is_empty(), "only from the room's list");
    point(&mut app, MenuPointerEvent::Click(0));
    assert_eq!(view(&app).title, "Tuesday ride");
    point(&mut app, MenuPointerEvent::Beside(1));
    assert_eq!(view(&app).title, "Solo spin");
    // One Back to the list, not two.
    app.world_mut()
        .resource_mut::<MenuState>()
        .queue(Action::Back);
    frames(&mut app, 3);
    assert_eq!(page(&app), Some(Page::Sub(Sub::OpenRooms)));
    // While the camera goes back the board is no target at a moving place.
    app.world_mut()
        .resource_mut::<MenuState>()
        .queue(Action::Back);
    frames(&mut app, 3);
    assert_eq!(
        (page(&app), camera(&app)),
        (Some(Page::Room), Some(View::Home))
    );
    assert!(app.world().resource::<WorkshopView>().moving);
    assert!(view(&app).things.is_empty(), "{:?}", view(&app).things);
    wait(&mut app, 2.0);
    assert_eq!(on_wall(&view(&app)), t);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Every 60 s at the wall, every 30 s on the page, not at the bikes, and
/// never in a ride.
#[test]
fn the_server_is_asked_in_time_and_never_in_a_ride() {
    let dir = temp("rooms-refresh");
    let mut app = app_with(&dir, &["--start-room"]);
    let server = serve(&mut app, three());
    to_the_list(&mut app);
    assert_eq!(server.asked(), 1);
    wait(&mut app, 50.0);
    assert_eq!(server.asked(), 1);
    wait(&mut app, 130.0);
    assert_eq!(server.asked(), 4, "every 60 s");
    open_page(&mut app);
    let before = server.asked();
    wait(&mut app, 95.0);
    assert_eq!(server.asked() - before, 3, "every 30 s");
    // Opened once more, not only the first time: at once.
    app.world_mut()
        .resource_mut::<MenuState>()
        .queue(Action::Show(Page::Room));
    wait(&mut app, 10.0);
    let before = server.asked();
    open_page(&mut app);
    assert_eq!(server.asked() - before, 1, "on opening");
    // Among the bikes nobody sees the board.
    run(&mut app, &["workshop open"]);
    app.world_mut()
        .resource_mut::<MenuState>()
        .queue(Action::Hide(Page::Room));
    app.world_mut().resource_mut::<MenuState>().menu.hide();
    frames(&mut app, 5);
    assert_eq!(camera(&app), Some(View::List(Shot::Bike)));
    let before = server.asked();
    wait(&mut app, 200.0);
    assert_eq!(server.asked(), before);
    // In a ride.
    run(&mut app, &["ride.switch --route hills"]);
    until(&mut app, "the ride", riding);
    let before = server.asked();
    wait(&mut app, 200.0);
    assert_eq!(server.asked(), before, "in a ride");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The list changes under the rider's hand: the row stays; the room of an
/// open card closes and the card says so, without *Join*.
#[test]
fn a_changed_list_keeps_the_row_and_a_closed_room_says_so() {
    let dir = temp("rooms-change");
    let mut app = app_with(&dir, &["--start-room"]);
    let server = serve(&mut app, three());
    to_the_list(&mut app);
    open_page(&mut app);
    let mut hand = Driver::new(&mut app, Via::Keys);
    app.world_mut()
        .resource_mut::<MenuState>()
        .queue(Action::Down);
    frames(&mut app, 3);
    let on = |app: &App| {
        let v = view(app);
        v.items[v.focused].clone()
    };
    assert_eq!(on(&app), "Solo spin");
    server.now(info(&[
        room("solo", "Solo spin", 1, false),
        room("a", "Alpine loop", 9, false),
        room("b", "Bakery run", 8, false),
    ]));
    wait(&mut app, 31.0);
    assert_eq!(view(&app).items[0], "Alpine loop");
    assert_eq!(on(&app), "Solo spin");
    assert!(hand.pick(&mut app, "Solo spin"));
    server.now(info(&[]));
    wait(&mut app, 31.0);
    let v = view(&app);
    assert_eq!(v.title, "Solo spin");
    assert_eq!(v.status, "This room has closed.");
    assert_eq!(v.items, ["Back"]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// No answer, an error and a server that keeps silent: the board and the
/// page say so, the frames go on, nobody can join, the questions come less
/// often; *Try again* asks at once.
#[test]
fn offline_says_so_and_try_again_asks() {
    let dir = temp("rooms-offline");
    let mut app = app_with(&dir, &["--start-room"]);
    let server = serve(&mut app, three());
    to_the_list(&mut app);
    open_page(&mut app);
    for answer in [Answer::Refused, Answer::Status(503), Answer::Silent] {
        server.now(three());
        wait(&mut app, 300.0);
        assert!(view(&app).status.starts_with("Updated "));
        server.now(answer);
        wait(&mut app, 55.0);
        let v = view(&app);
        assert!(
            v.status.starts_with("Cannot reach the server. Last seen "),
            "{}",
            v.status
        );
        assert_eq!(v.items[..2], ["Try again", "Tuesday ride"]);
        assert!(v.list.as_ref().unwrap()[1].grey);
        assert_eq!(board(&app).board.lines()[1], "No answer");
        point(&mut app, MenuPointerEvent::Click(1));
        assert_eq!(view(&app).items, ["Try again", "Back"]);
        app.world_mut()
            .resource_mut::<MenuState>()
            .queue(Action::Back);
        frames(&mut app, 3);
    }
    server.now(Answer::Refused);
    wait(&mut app, 30.0);
    let before = server.asked();
    wait(&mut app, 600.0);
    let asked = server.asked() - before;
    assert!((2..=6).contains(&asked), "{asked} in 10 min");
    server.now(three());
    let before = server.asked();
    run(&mut app, &["room.ask"]);
    frames(&mut app, 3);
    assert_eq!(server.asked(), before + 1);
    assert_eq!(view(&app).items[0], "Tuesday ride");
    let _ = std::fs::remove_dir_all(&dir);
}

/// *Try again* on a card pressed twice: the answer puts *Join* in its place,
/// and the second press must not ride. A moment later it does.
#[test]
fn a_second_try_again_is_not_a_join() {
    for via in [Via::Keys, Via::Pad, Via::Touch] {
        let dir = temp(&format!("rooms-twice-{via:?}"));
        let mut app = app_with(&dir, &["--start-room"]);
        let server = serve(&mut app, three());
        to_the_list(&mut app);
        open_page(&mut app);
        let mut hand = Driver::new(&mut app, via);
        assert!(hand.pick(&mut app, "Tuesday ride"));
        server.now(Answer::Refused);
        wait(&mut app, 31.0);
        let v = view(&app);
        assert_eq!(v.items, ["Try again", "Back"], "{via:?}");
        server.now(three());
        assert!(hand.select(&mut app, 0));
        frames(&mut app, 3);
        assert_eq!(view(&app).items, ["Join", "Back"], "{via:?}");
        let asked = server.asked();
        hand.select(&mut app, 0);
        frames(&mut app, 3);
        assert!(matches!(page(&app), Some(Page::Sub(Sub::OpenRoom(_)))));
        assert_eq!(server.asked(), asked, "{via:?}: joins");
        wait(&mut app, 1.0);
        hand.select(&mut app, 0);
        frames(&mut app, 3);
        assert_eq!(page(&app), Some(Page::LoadingRide), "{via:?}");
        assert_eq!(server.asked(), asked + 1);
        run(&mut app, &["ride.cancel"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Back from a long ride the list of before is not shown as today's: the
/// board asks, nobody joins, until the server answers.
#[test]
fn an_old_list_is_not_shown_as_todays() {
    let dir = temp("rooms-old");
    let mut app = app_with(&dir, &["--start-room"]);
    let server = serve(&mut app, three());
    to_the_list(&mut app);
    assert_eq!(board(&app).board.lines()[1], "Tuesday ride 3");
    run(&mut app, &["ride.switch --route hills"]);
    until(&mut app, "the ride", riding);
    wait(&mut app, 200.0);
    server.now(Answer::Silent);
    run(&mut app, &["ride.end"]);
    until(&mut app, "the room", |w| {
        w.resource::<MenuState>().menu.page() == Some(Page::Room)
    });
    frames(&mut app, 3);
    assert_eq!(board(&app).board.lines()[1], "Asking");
    open_page(&mut app);
    let v = view(&app);
    assert_eq!(v.status, "Asking the server …");
    assert!(v.list.as_ref().unwrap()[0].grey);
    server.answers_late(info(&[room("solo", "Solo spin", 2, false)]));
    frames(&mut app, 3);
    assert_eq!(board(&app).board.lines()[1], "Solo spin 2");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The server is switched off while its answer is on the way: that answer
/// fills nothing any more.
#[test]
fn a_late_answer_of_a_switched_off_server_is_not_read() {
    let dir = temp("rooms-late");
    let mut app = app_with(&dir, &["--start-room"]);
    let server = serve(&mut app, Answer::Silent);
    to_the_list(&mut app);
    open_page(&mut app);
    assert_eq!(server.asked(), 1);
    run(&mut app, &["set net.public_server off"]);
    frames(&mut app, 3);
    server.answers_late(three());
    frames(&mut app, 5);
    assert_eq!(board(&app).board.lines()[1], "Server is off");
    assert_eq!(
        view(&app).items,
        ["Join with a link", "Host a ride", "Back"]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// `net.public_server` off: not one question, and board, row and page say
/// it; switched on again, the rooms come at once.
#[test]
fn a_switched_off_server_is_never_asked() {
    let dir = temp("rooms-off");
    let mut app = app_with(&dir, &["--start-room"]);
    run(&mut app, &["set net.public_server off"]);
    let server = serve(&mut app, three());
    to_the_list(&mut app);
    open_page(&mut app);
    wait(&mut app, 200.0);
    let v = view(&app);
    assert_eq!(server.asked(), 0);
    assert!(v.status.contains("switched off"), "{}", v.status);
    assert_eq!(v.items, ["Join with a link", "Host a ride", "Back"]);
    assert_eq!(board(&app).board.lines()[1], "Server is off");
    run(&mut app, &["room.ask", "room.join tuesday"]);
    frames(&mut app, 3);
    assert_eq!(server.asked(), 0);
    no_ride(&app);
    app.world_mut()
        .resource_mut::<MenuState>()
        .queue(Action::Show(Page::Room));
    frames(&mut app, 3);
    open_page(&mut app);
    run(&mut app, &["set net.public_server default"]);
    frames(&mut app, 3);
    assert_eq!(view(&app).items[0], "Tuesday ride");
    // And off once more: nothing of its rooms is left.
    run(&mut app, &["set net.public_server off"]);
    frames(&mut app, 3);
    assert_eq!(view(&app).items.len(), 3);
    let _ = std::fs::remove_dir_all(&dir);
}

/// *Join* without a trainer asks first (never the test rider by accident);
/// the room fills up meanwhile: why, in the room, and the way to the others.
#[test]
fn join_asks_for_the_trainer_and_says_why_it_failed() {
    let dir = temp("rooms-join-fails");
    let mut app = app_built(&dir, &["--start-room"], |_| ());
    let server = serve(&mut app, info(&[room("tuesday", "Tuesday ride", 3, false)]));
    to_the_list(&mut app);
    open_page(&mut app);
    let mut hand = Driver::new(&mut app, Via::Pad);
    assert!(hand.pick(&mut app, "Tuesday ride"));
    let before = server.asked();
    assert!(hand.pick(&mut app, "Join"));
    frames(&mut app, 3);
    assert_eq!(page(&app), Some(Page::NoTrainer));
    assert_eq!(server.asked(), before, "nothing joins yet");
    server.now(Answer::Status(404));
    assert!(hand.pick(&mut app, "Ride with the test rider"));
    until(&mut app, "the page", |w| {
        w.resource::<MenuState>().menu.page() == Some(Page::NotStarted)
    });
    let v = view(&app);
    let why = v.text.join(" ");
    assert!(why.contains("Tuesday ride is not open any more"), "{why}");
    assert_eq!(v.items, ["Open rooms", "Close"]);
    no_ride(&app);
    // It has ended, and says so with a title nobody can read here.
    let odd = serde_json::json!({"state": "ended", "title": "\u{202e}東京 Z\u{335}a\u{301}"});
    server.now(Answer::Said(404, odd.to_string()));
    run(&mut app, &["room.join tuesday"]);
    until(&mut app, "why", |w| {
        w.resource::<MenuView>().text.join(" ") == "Za has ended"
    });
    // A join can be cancelled while the server is asked: no page follows.
    server.now(Answer::Silent);
    app.world_mut()
        .resource_mut::<MenuState>()
        .queue(Action::Close);
    frames(&mut app, 3);
    run(&mut app, &["room.join tuesday"]);
    frames(&mut app, 5);
    assert_eq!(page(&app), Some(Page::LoadingRide));
    run(&mut app, &["ride.cancel"]);
    frames(&mut app, 60);
    assert_eq!(page(&app), Some(Page::Room));
    no_ride(&app);
    let _ = std::fs::remove_dir_all(&dir);
}

/// *Join* rides with a real server on this computer, and *Ride again*
/// remembers the room.
#[test]
fn join_rides_and_ride_again_knows_the_room() {
    let dir = temp("rooms-join");
    let mut app = app_with(&dir, &["--start-room"]);
    let (addr, cert, stop, thread) = crate::connection::tests::remote_server(0);
    let text = serde_json::json!({
        "join": format!("ocw://{addr}?cert={cert}"),
        "webtransport": format!("https://{addr}"),
        "cert_hashes": [cert],
        "any_start": true,
        "rooms": [],
    })
    .to_string();
    serve(&mut app, Answer::Info(text.clone()));
    app.insert_resource(crate::ride::public::PublicFetcher(Arc::new(
        move |_: &str| Ok(text.clone()),
    )));
    to_the_list(&mut app);
    open_page(&mut app);
    let mut hand = Driver::new(&mut app, Via::Keys);
    assert!(hand.pick(&mut app, "Public ride"));
    assert!(hand.pick(&mut app, "Join"));
    until(&mut app, "the shared ride", riding);
    let again = app
        .world()
        .resource::<crate::ride::again::LastRides>()
        .last()
        .cloned()
        .expect("kept");
    assert_eq!(
        (again.again.as_str(), again.with.as_str()),
        ("room.join main", "Public ride")
    );
    assert!(again.is_valid());
    stop.store(true, Ordering::SeqCst);
    thread.join().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}
