//! Waiting for a planned ride's room on its card (spec 3.2.8 stage 8) as the
//! rider meets it: the countdown, how many wait, joining by itself and how
//! to stop it, every other end, the network gone, a computer that slept or
//! has the wrong time. Headless, with the desktop's plugins; the server from
//! memory has a clock of its own that runs with the app.

use std::path::Path;
use std::sync::{Arc, Mutex};

use bevy::prelude::*;
use ocw_client::menu::model::{Action, Page};
use ocw_client::menu::open_rooms::key_of;
use ocw_client::menu::pages::Page as Sub;
use ocw_client::menu::planned_time::LocalZone;
use ocw_render::menu::{MenuPointerEvent, MenuView};
use ocw_sky::Zone;
use ocw_ui::menu::MenuState;
use ocw_ui::menu_walk::{Driver, Via};
use ocw_ui::planned::PlannedSource;
use ocw_ui::rooms::{RoomsSource, TextInbox};
use serde_json::{Value, json};

use crate::open_rooms_tests::{Answer, Server, info, point, room, serve, wait};
use crate::planned_rides_tests::{HOUR, NOW, RIDES, ride};
use crate::room_list_tests::{frames, page, riding, to_the_list, until, view};
use crate::room_tests::{no_ride, run};
use crate::walk_tests::{app_built, app_with, temp};

pub(crate) const MIN: i64 = 60_000;
pub(crate) const ROOM: &str = "https://rooms.invalid/join.json?room=ride-7";

/// What the server says of the ride's room.
#[derive(Clone)]
pub(crate) enum Said {
    /// It opens then; the ride starts 15 min later.
    Planned(i64),
    /// One of its last words, with a reason.
    Over(&'static str, Option<&'static str>),
    Open {
        full: bool,
    },
    /// An older server.
    NoSuchRoom,
    /// The network is gone (for the list of rides too).
    Nothing,
    /// The question or its answer is lost on the way: no word at all.
    Silent,
}

pub(crate) struct Host {
    /// Its time (Unix ms).
    pub(crate) now: i64,
    rides: Vec<Value>,
    said: Said,
    /// The questions for the room: when, and the address.
    asked: Vec<(i64, String)>,
}

#[derive(Resource, Clone)]
pub(crate) struct Hosted(pub(crate) Arc<Mutex<Host>>);

impl Hosted {
    pub(crate) fn says(&self, said: Said) {
        self.0.lock().unwrap().said = said;
    }
    pub(crate) fn rides(&self, rides: Vec<Value>) {
        self.0.lock().unwrap().rides = rides;
    }
    pub(crate) fn now(&self) -> i64 {
        self.0.lock().unwrap().now
    }
    pub(crate) fn asked(&self) -> Vec<(i64, String)> {
        self.0.lock().unwrap().asked.clone()
    }

    fn answer(&self, url: &str) -> Result<(u16, String), String> {
        let mut h = self.0.lock().unwrap();
        if url.starts_with(ROOM) {
            let now = h.now;
            h.asked.push((now, url.into()));
        }
        if matches!(h.said, Said::Nothing | Said::Silent) {
            return Err("connection refused".into());
        }
        if url == RIDES {
            return Ok((200, Value::from(h.rides.clone()).to_string()));
        }
        if !url.starts_with(ROOM) {
            return Ok((404, "no such ride".into()));
        }
        let with = |state: &str| json!({"room": "ride-7", "state": state, "now": h.now});
        let mut v = match h.said {
            Said::Open { full } => {
                return Ok((200, joined_info(full)));
            }
            Said::NoSuchRoom => return Ok((404, "no such room".into())),
            Said::Over(state, why) => {
                let mut v = with(state);
                if let Some(w) = why {
                    v["reason"] = w.into();
                }
                v
            }
            Said::Planned(opens) => {
                let mut v = with("planned");
                (v["opens_at"], v["starts_at"]) = (opens.into(), (opens + 15 * MIN).into());
                v
            }
            Said::Nothing | Said::Silent => unreachable!(),
        };
        v["waiting"] = 3.into();
        Ok((404, v.to_string()))
    }
}

/// The open room's own join info.
fn joined_info(full: bool) -> String {
    let Answer::Info(all) = info(&[]) else {
        unreachable!()
    };
    let mut v: Value = serde_json::from_str(&all).unwrap();
    (v["room"], v["full"], v["riders"]) = ("ride-7".into(), full.into(), 3.into());
    v.to_string()
}

/// The computer's clock beside the server's (ms).
#[derive(Resource)]
pub(crate) struct Wrong(pub(crate) i64);

/// The rooms the app joined.
#[derive(Resource, Default)]
pub(crate) struct Joined(Vec<String>);

/// The app, its list open; the ride's room opens in `opens` (ms).
pub(crate) struct Test {
    pub(crate) app: App,
    pub(crate) host: Hosted,
    pub(crate) rooms: Server,
}

fn test(dir: &Path, opens: i64) -> Test {
    with(app_with(dir, &["--start-room"]), opens)
}

pub(crate) fn with(mut app: App, opens: i64) -> Test {
    one_thread(&mut app);
    let host = Hosted(Arc::new(Mutex::new(Host {
        now: NOW,
        rides: Vec::new(),
        said: Said::Planned(0),
        asked: Vec::new(),
    })));
    app.insert_resource(host.clone())
        .insert_resource(Wrong(0))
        .init_resource::<Joined>()
        // Its clock runs with the app's.
        .add_systems(First, |t: Res<Time<Real>>, h: Res<Hosted>| {
            h.0.lock().unwrap().now += t.delta().as_millis() as i64;
        });
    let mut source = app.world().resource::<PlannedSource>().clone();
    let h = host.clone();
    source.fetch = Arc::new(move |url: String, inbox: TextInbox| {
        let said = h.answer(&url);
        if !matches!(h.0.lock().unwrap().said, Said::Silent) {
            *inbox.lock().unwrap() = Some(said);
        }
    });
    source.now = Some(|w| w.resource::<Hosted>().now() + w.resource::<Wrong>().0);
    source.zone = Some(LocalZone::Named(Zone::get("Europe/Berlin").unwrap()));
    let rooms = serve(&mut app, info(&[]));
    let mut join = app.world().resource::<RoomsSource>().clone();
    join.join = |w, j| {
        w.resource_mut::<Joined>().0.push(j.room.clone());
        Ok("joining".into())
    };
    join.joined = |_| Some(Ok(()));
    app.insert_resource(join);
    app.insert_resource(source);
    let mut t = Test { app, host, rooms };
    t.plan(NOW + opens);
    to_the_list(&mut t.app);
    t
}

/// The app's systems run one after another on the test's own thread. These
/// tests let minutes and hours pass, tens of thousands of frames; with
/// Bevy's threads all apps of the test run share one pool, and a frame was
/// mostly waiting for it (15 min for `ride_line_tests` on Windows).
fn one_thread(app: &mut App) {
    let mut schedules = app.world_mut().resource_mut::<Schedules>();
    for (_, s) in schedules.iter_mut() {
        s.set_executor(bevy::ecs::schedule::SingleThreadedExecutor::new());
    }
}

/// Until the app has heard something from the server, within `s` seconds of
/// the app's time: how fast the machine is does not matter.
pub(crate) fn hears(app: &mut App, what: &str, s: f64, done: impl Fn(&World) -> bool) {
    for _ in 0..(s * 4.0) as usize {
        wait(app, 0.25);
        if done(app.world()) {
            return;
        }
    }
    let log = run(app, &[]);
    panic!(
        "not within {s} s of the app: {what}\npage {:?}\n{log}",
        page(app)
    );
}

pub(crate) fn card() -> Page {
    Page::Sub(Sub::PlannedRide(key_of("7")))
}

impl Test {
    /// The room opens at `opens`, by the list and by its own word.
    pub(crate) fn plan(&mut self, opens: i64) {
        self.host.says(Said::Planned(opens));
        let r = ride(7, "Tuesday ride", opens + 15 * MIN);
        self.host.rides(vec![r]);
    }
    /// The room is open for both questions.
    pub(crate) fn opens(&self, full: bool) {
        self.host.says(Said::Open { full });
        self.rooms
            .now(info(&[room("ride-7", "Tuesday ride", 3, full)]));
    }
    pub(crate) fn open_card(&mut self) {
        queue(
            &mut self.app,
            Action::OpenSub(Sub::PlannedRide(key_of("7"))),
        );
        wait(&mut self.app, 1.0);
        assert_eq!(page(&self.app), Some(card()));
    }
    fn view(&self) -> MenuView {
        view(&self.app)
    }
    fn big(&self) -> String {
        self.view().emphasis.concat()
    }
    /// The countdown on the card (s).
    fn left(&self) -> i64 {
        let big = self.big();
        let t = big.strip_prefix("Opens in ").expect(&big);
        t.split(':')
            .fold(0, |s, p| s * 60 + p.parse::<i64>().unwrap())
    }
    pub(crate) fn joined(&self) -> usize {
        self.app.world().resource::<Joined>().0.len()
    }
    fn says(&self, line: &str) -> bool {
        self.view().text.iter().any(|t| t.contains(line))
    }
    /// It stays on its card and does not join.
    fn stays(&mut self, why: &str) {
        wait(&mut self.app, 40.0);
        assert_eq!(self.joined(), 0, "{why}");
        assert_eq!(page(&self.app), Some(card()), "{why}");
        no_ride(&self.app);
    }
}

pub(crate) fn queue(app: &mut App, a: Action) {
    app.world_mut().resource_mut::<MenuState>().queue(a);
    frames(app, 4);
}

pub(crate) fn done(dir: &Path) {
    let _ = std::fs::remove_dir_all(dir);
}

/// The list has asked for the room, but its answer arrives just as the
/// card opens. It must not put off the card's own request for a poll period.
#[test]
fn list_reply_as_the_card_opens() {
    let dir = temp("wait-list-reply");
    let mut t = test(&dir, 2 * MIN);
    let held = Arc::new(Mutex::new(None));
    let fetch = t.app.world().resource::<PlannedSource>().fetch.clone();
    let (to_hold, other) = (held.clone(), fetch.clone());
    t.app.world_mut().resource_mut::<PlannedSource>().fetch = Arc::new(move |url, inbox| {
        if url == ROOM {
            *to_hold.lock().unwrap() = Some(inbox);
        } else {
            other(url, inbox);
        }
    });
    queue(&mut t.app, Action::OpenSub(Sub::PlannedRides));
    hears(&mut t.app, "the list's room request", 3.0, |_| {
        held.lock().unwrap().is_some()
    });
    t.app.world_mut().resource_mut::<PlannedSource>().fetch = fetch.clone();
    // Menu input follows the room checks. Deliver the reply before the
    // first room check that sees the new card.
    t.app
        .world_mut()
        .resource_mut::<MenuState>()
        .queue(Action::OpenSub(Sub::PlannedRide(key_of("7"))));
    t.app.update();
    assert_eq!(page(&t.app), Some(card()));
    fetch(ROOM.into(), held.lock().unwrap().take().unwrap());
    wait(&mut t.app, 1.0);
    assert_eq!(view(&t.app).items[0], "Do not join");
    assert!(t.host.asked().iter().any(|(_, u)| u.contains("&wait=")));
    done(&dir);
}

/// From more than an hour before to the open room: the date, then the
/// countdown second by second with how many wait, a notice, and the ride –
/// joined once.
#[test]
fn the_open_card_counts_down_and_joins_by_itself() {
    let dir = temp("wait-joins");
    let mut t = test(&dir, 61 * MIN);
    t.open_card();
    let v = t.view();
    assert!(v.emphasis.is_empty(), "{:?}", v.emphasis);
    assert!(t.says("opens 11:01, in 61 min") || t.says("opens 11:01, in 1 h 1"));
    assert!(v.status.contains("last hour"), "{}", v.status);
    assert_eq!(v.items, ["Subscribe", "Add to my calendar", "Back"]);
    // The hour begins.
    wait(&mut t.app, 125.0);
    let v = t.view();
    assert_eq!(
        v.text[..2],
        ["It joins by itself then.", "3 riders waiting"]
    );
    let rows = ["Do not join", "Subscribe", "Add to my calendar", "Back"];
    assert_eq!(v.items, rows);
    // Steady: each second one less, over many answers of the server.
    let mut last = t.left();
    assert!((3400..3600).contains(&last), "{last}");
    for _ in 0..150 {
        wait(&mut t.app, 1.0);
        let now = t.left();
        assert_eq!(now, last - 1);
        last = now;
    }
    wait(&mut t.app, last as f64 - 5.0);
    assert!((4..=6).contains(&t.left()), "{}", t.big());
    assert_eq!(t.joined(), 0);
    // Its time comes, the server is a little late.
    wait(&mut t.app, 10.0);
    assert_eq!(t.big(), "Opening …");
    t.stays("the room is not open");
    let listed = t.rooms.asked();
    t.host.says(Said::Open { full: false });
    until(&mut t.app, "the notice", |w| {
        let v = w.resource::<MenuView>();
        v.emphasis == ["Joining in 3 s"] && v.text[0] == "The room is open."
    });
    frames(&mut t.app, 2);
    assert!(t.rooms.asked() > listed, "the list of rooms is asked too");
    assert_eq!(t.view().items[0], "Do not join", "it can be stopped still");
    wait(&mut t.app, 2.5);
    assert_eq!((t.joined(), t.big()), (0, "Joining in 1 s".into()));
    wait(&mut t.app, 3.0);
    assert_eq!(t.app.world().resource::<Joined>().0, ["ride-7"]);
    wait(&mut t.app, 60.0);
    assert_eq!(t.joined(), 1, "once");
    done(&dir);
}

/// One press stops it, on every device, also in the last seconds; then
/// *Join* comes and is the rider's. The same press takes it back.
#[test]
fn one_press_stops_it() {
    for via in [Via::Keys, Via::Pad, Via::Touch] {
        for late in [false, true] {
            let what = format!("{via:?} {late}");
            let dir = temp(&format!("wait-stop-{via:?}-{late}"));
            let mut t = test(&dir, 5 * MIN);
            let mut hand = Driver::new(&mut t.app, via);
            assert!(hand.pick(&mut t.app, "Planned rides"));
            assert!(hand.pick(&mut t.app, "Tuesday ride"));
            wait(&mut t.app, 2.0);
            assert_eq!(t.view().focused, 0, "{what}");
            let press = |t: &mut Test, hand: &mut Driver| {
                hand.select(&mut t.app, 0);
                frames(&mut t.app, 2);
            };
            if late {
                t.opens(false);
                until(&mut t.app, "the notice", |w| {
                    w.resource::<MenuView>().emphasis == ["Joining in 3 s"]
                });
                press(&mut t, &mut hand);
            } else {
                press(&mut t, &mut hand);
                assert!(t.says("You join by hand then."), "{what}");
                // The second half of a double press changes nothing.
                press(&mut t, &mut hand);
                assert_eq!(t.view().items[0], "Join when it opens", "{what}");
                wait(&mut t.app, 1.0);
                press(&mut t, &mut hand);
                assert_eq!(t.view().items[0], "Do not join", "{what}");
                wait(&mut t.app, 1.0);
                press(&mut t, &mut hand);
                // The server does not count this rider any more.
                let before = t.host.asked().len();
                wait(&mut t.app, 35.0);
                let asked = t.host.asked();
                assert!(asked.len() > before);
                assert!(asked[before..].iter().all(|(_, u)| u == ROOM), "{asked:?}");
                t.opens(false);
            }
            t.stays(&what);
            let v = t.view();
            assert_eq!(v.items[0], "Join", "{what}");
            assert!(v.emphasis.is_empty());
            press(&mut t, &mut hand);
            wait(&mut t.app, 2.0);
            assert_eq!(t.joined(), 1, "{what}");
            done(&dir);
        }
    }
}

/// The frames (20 ms) from the notice until *Do not join* has gone.
fn frames_to_the_join(t: &mut Test) -> usize {
    until(&mut t.app, "the notice", notice);
    let mut n = 0;
    while t.view().items.first().is_some_and(|i| i == "Do not join") {
        frames(&mut t.app, 1);
        n += 1;
        assert!(n < 300, "it does not join");
    }
    n
}

fn notice(w: &World) -> bool {
    w.resource::<MenuView>().emphasis == ["Joining in 3 s"]
}

/// A press on *Do not join* counts as long as the row is on the screen: in
/// each of the last frames before the join, on every device, and also with
/// the mouse button or the finger still down when the time is over.
#[test]
fn a_press_in_the_last_frames_stops_it() {
    let dir = temp("wait-last-frames");
    let mut t = test(&dir, 5 * MIN);
    t.open_card();
    t.opens(false);
    let n = frames_to_the_join(&mut t);
    assert!((145..=155).contains(&n), "{n}");
    wait(&mut t.app, 1.0);
    assert_eq!(t.joined(), 1);
    done(&dir);
    for via in [Via::Keys, Via::Pad, Via::Touch] {
        let dir = temp(&format!("wait-last-frames-{via:?}"));
        let mut t = test(&dir, 5 * MIN);
        let mut hand = Driver::new(&mut t.app, via);
        for before in (1..=6).rev() {
            let what = format!("{via:?}, {before} frames before");
            t.app
                .world_mut()
                .resource_mut::<MenuState>()
                .queue(Action::Show(Page::Room));
            t.rooms.now(info(&[]));
            let opens = t.host.now() + 5 * MIN;
            t.plan(opens);
            run(&mut t.app, &["planned.ask"]);
            wait(&mut t.app, 2.0);
            t.open_card();
            assert!(!t.big().is_empty(), "{what}");
            t.opens(false);
            until(&mut t.app, "the notice", notice);
            frames(&mut t.app, n - before);
            assert_eq!(t.view().items[0], "Do not join", "{what}");
            assert_eq!(t.joined(), 0, "{what}");
            hand.select(&mut t.app, 0);
            t.stays(&what);
            assert_eq!(t.view().items[0], "Join", "{what}");
        }
        done(&dir);
    }
    // The button goes down before the time is over, and up after it.
    let dir = temp("wait-last-frames-held");
    let mut t = test(&dir, 5 * MIN);
    t.open_card();
    t.opens(false);
    until(&mut t.app, "the notice", notice);
    frames(&mut t.app, n - 3);
    let button = |t: &mut Test, down: bool| {
        let mut m = (t.app.world_mut()).resource_mut::<ButtonInput<MouseButton>>();
        if down {
            m.press(MouseButton::Left);
        } else {
            m.release(MouseButton::Left);
        }
    };
    button(&mut t, true);
    frames(&mut t.app, 10);
    assert_eq!((t.joined(), t.view().items[0].as_str()), (0, "Do not join"));
    button(&mut t, false);
    point(&mut t.app, MenuPointerEvent::Click(0));
    t.stays("released on Do not join");
    done(&dir);
    // One that stays down (it lies elsewhere) holds it up for a second.
    let dir = temp("wait-last-frames-rests");
    let mut t = test(&dir, 5 * MIN);
    t.open_card();
    t.opens(false);
    button(&mut t, true);
    let m = frames_to_the_join(&mut t);
    assert!((45..=60).contains(&(m - n)), "{n} {m}");
    done(&dir);
}

/// Only the open card: not the row in the list, not the wall, not a card
/// that was left while it counted or in its last seconds, and not one that
/// is opened when the room is open already.
#[test]
fn only_the_open_card_joins() {
    let dir = temp("wait-only-card");
    let mut t = test(&dir, 3 * MIN);
    // The list with the ride's card beside it.
    queue(&mut t.app, Action::OpenSub(Sub::PlannedRides));
    wait(&mut t.app, 2.0);
    let beside = t.view().companion.expect("its card beside the list");
    assert_eq!(beside.status, "Open the card: it joins by itself.");
    assert!(!beside.rows.iter().any(|r| r.label == "Do not join"));
    assert!(t.host.asked().iter().all(|(_, u)| u == ROOM), "not counted");
    t.opens(false);
    wait(&mut t.app, 60.0);
    assert_eq!(t.joined(), 0, "from the list");
    // Opened now: it has *Join*, and waits for a press.
    t.open_card();
    assert_eq!(t.view().items[0], "Join");
    t.stays("it was open before");
    queue(&mut t.app, Action::Show(Page::Room));
    wait(&mut t.app, 90.0);
    assert_eq!(t.joined(), 0, "from the wall");
    done(&dir);
    for late in [false, true] {
        let dir = temp(&format!("wait-left-{late}"));
        let mut t = test(&dir, 3 * MIN);
        t.open_card();
        assert!(!t.big().is_empty());
        if late {
            t.opens(false);
            until(&mut t.app, "the notice", |w| {
                w.resource::<MenuView>().emphasis == ["Joining in 3 s"]
            });
        }
        queue(&mut t.app, Action::Back);
        t.opens(false);
        wait(&mut t.app, 90.0);
        assert_eq!(t.joined(), 0, "left, {late}");
        done(&dir);
    }
}

/// A ride that begins while the card counts down: nothing pulls the rider
/// out of it, and nobody is asked.
#[test]
fn never_during_a_ride() {
    let dir = temp("wait-in-a-ride");
    let mut t = test(&dir, 3 * MIN);
    t.open_card();
    run(&mut t.app, &["ride.switch --route hills"]);
    until(&mut t.app, "the ride", riding);
    let before = t.host.asked().len();
    t.opens(false);
    wait(&mut t.app, 240.0);
    assert!(riding(t.app.world()));
    assert_eq!((t.joined(), t.host.asked().len()), (0, before));
    done(&dir);
}

/// A full room is not joined, by neither of the two answers; when a place is
/// free, *Join* is the rider's.
#[test]
fn a_full_room_is_not_joined() {
    for listed in [false, true] {
        let dir = temp(&format!("wait-full-{listed}"));
        let mut t = test(&dir, 3 * MIN);
        t.open_card();
        assert!(!t.big().is_empty());
        if listed {
            t.opens(true);
        } else {
            t.host.says(Said::Open { full: true });
        }
        t.stays("full");
        let v = t.view();
        assert_eq!(v.status, "Its room is full.");
        assert_eq!(v.items, ["Add to my calendar", "Back"]);
        assert!(v.emphasis.is_empty());
        t.opens(false);
        t.stays("a place is free");
        assert_eq!(t.view().items[0], "Join");
        done(&dir);
    }
    // The list still says that there is a place.
    let dir = temp("wait-full-by-its-word");
    let mut t = test(&dir, 3 * MIN);
    t.open_card();
    t.opens(false);
    t.host.says(Said::Open { full: true });
    t.stays("its own word is full");
    done(&dir);
}

/// Without a trainer the room's question comes over the card, once; back
/// from it nothing joins by itself.
#[test]
fn without_a_trainer_it_asks_first() {
    let dir = temp("wait-no-trainer");
    let file = dir.join("none.toml");
    let start = ["--start-room", "--devices-file", file.to_str().unwrap()];
    let app = app_built(&dir, &start, |a| {
        a.insert_resource(crate::devices::DeviceIo {
            connect: Box::new(|_, _| panic!("nothing to connect to")),
            scan: Arc::new(|_, _, _| Ok(())),
            ant: None,
        });
    });
    let mut t = with(app, 3 * MIN);
    t.open_card();
    t.opens(false);
    until(&mut t.app, "the question", |w| {
        w.resource::<MenuState>().menu.page() == Some(Page::NoTrainer)
    });
    // It came by itself: a press meant for *Do not join* does not answer it.
    let mut hand = Driver::new(&mut t.app, Via::Keys);
    for _ in 0..4 {
        hand.select(&mut t.app, 0);
        point(&mut t.app, MenuPointerEvent::Click(1));
        assert_eq!(page(&t.app), Some(Page::NoTrainer));
        assert_eq!(t.joined(), 0);
    }
    wait(&mut t.app, 30.0);
    assert_eq!(t.joined(), 0);
    no_ride(&t.app);
    queue(&mut t.app, Action::Back);
    t.stays("back from the question");
    // The rider's own press asks again, and the answer rides.
    point(&mut t.app, MenuPointerEvent::Click(0));
    assert_eq!(page(&t.app), Some(Page::NoTrainer));
    assert!(hand.pick(&mut t.app, "Ride with the test rider"));
    wait(&mut t.app, 2.0);
    assert_eq!(t.joined(), 1);
    done(&dir);
}

/// Cancelled, failed and over: the countdown gives way to the reason, and
/// the room is not joined. The first three are what the hosting service
/// says, whole sentences: nothing is said twice.
#[test]
fn the_ends_are_said() {
    for (state, why, says) in [
        (
            "cancelled",
            Some("This ride was cancelled by the organiser."),
            "This ride was cancelled by the organiser.",
        ),
        (
            "failed",
            Some("This ride's room did not open."),
            "This ride's room did not open.",
        ),
        (
            "ended",
            Some("This ride is over – thank you for riding!"),
            "This ride is over – thank you for riding!",
        ),
        (
            "cancelled",
            Some("Too much snow!"),
            "This ride is cancelled: Too much snow!",
        ),
        ("cancelled", None, "This ride is cancelled."),
        (
            "failed",
            Some("its world did not load"),
            "Its room could not be opened: its world did not load.",
        ),
        ("ended", None, "This ride is over."),
    ] {
        let dir = temp(&format!("wait-end-{state}-{}", says.len()));
        let mut t = test(&dir, 3 * MIN);
        t.open_card();
        assert!(!t.big().is_empty());
        t.host.says(Said::Over(state, why));
        t.stays(says);
        let v = t.view();
        assert_eq!(v.status, says);
        assert_eq!(v.items, ["Back"]);
        assert!(v.emphasis.is_empty());
        assert!(!t.says("joins by itself"));
        done(&dir);
    }
    // It leaves the list, its room says nothing of it.
    let dir = temp("wait-gone");
    let mut t = test(&dir, 3 * MIN);
    t.open_card();
    t.host.rides(Vec::new());
    t.host.says(Said::NoSuchRoom);
    t.stays("gone");
    let v = t.view();
    assert_eq!(v.status, "This ride is no longer planned.");
    assert!(v.emphasis.is_empty(), "{:?}", v.emphasis);
    done(&dir);
}

/// The ride is moved while its card counts down: the new time is said and the
/// countdown follows it, whichever of the server's two answers knows first.
#[test]
fn a_moved_ride_is_counted_down_to_its_new_time() {
    for list_first in [false, true] {
        let dir = temp(&format!("wait-moved-{list_first}"));
        let mut t = test(&dir, 5 * MIN);
        t.open_card();
        assert!((290..300).contains(&t.left()), "{}", t.big());
        let opens = NOW + 25 * MIN;
        if list_first {
            t.host
                .rides(vec![ride(7, "Tuesday ride", opens + 15 * MIN)]);
            run(&mut t.app, &["planned.ask"]);
            wait(&mut t.app, 2.0);
            assert!(t.view().emphasis.is_empty(), "{}", t.big());
        }
        t.plan(opens);
        t.stays("moved");
        let v = t.view();
        assert_eq!(v.status, "New time: it was today 10:20.");
        let left = (opens - t.host.now()) / 1000;
        assert!((t.left() - left).abs() <= 1, "{} {left}", t.big());
        assert_eq!(v.items[0], "Do not join");
        // Hours later: no countdown, but the hour before it will come.
        t.plan(NOW + 3 * HOUR);
        t.stays("moved again");
        assert!(t.view().emphasis.is_empty());
        t.opens(false);
        t.stays("nobody was told of the opening");
        assert_eq!(t.view().items[0], "Join");
        done(&dir);
    }
}

/// The network goes while the card counts down: it goes on counting, says
/// so, tries again, and joins when the server is back.
#[test]
fn offline_it_counts_on_and_tries_again() {
    let dir = temp("wait-offline");
    let mut t = test(&dir, 3 * MIN);
    t.open_card();
    let before = t.left();
    t.host.says(Said::Nothing);
    t.rooms.now(Answer::Refused);
    wait(&mut t.app, 60.0);
    assert_eq!(t.left(), before - 60);
    assert!(t.says("No answer, trying again …"), "{:?}", t.view().text);
    assert!(t.view().status.starts_with("Cannot reach the server."));
    assert_eq!(t.view().items[0], "Do not join");
    let asked = t.host.asked().len();
    wait(&mut t.app, 130.0);
    assert_eq!(t.big(), "Opening …");
    assert!(t.host.asked().len() > asked + 20, "it tries again");
    assert_eq!(t.joined(), 0);
    t.opens(false);
    wait(&mut t.app, 8.0);
    assert_eq!(t.joined(), 1);
    done(&dir);
}

/// Its room does not open: after five minutes the card says so, and ten
/// minutes after the start it promises nothing any more, as it would not
/// join. *Join* is there when the room opens after all.
#[test]
fn a_room_that_never_opens() {
    let dir = temp("wait-overdue");
    let mut t = test(&dir, 2 * MIN);
    t.open_card();
    wait(&mut t.app, 6.0 * 60.0);
    assert_eq!(t.big(), "Opening …");
    assert!(t.says("opens 10:02, any moment"), "{:?}", t.view().text);
    wait(&mut t.app, 90.0);
    assert_eq!(t.big(), "Not open yet");
    assert!(t.says("It joins by itself once open."));
    assert!(t.says("not open yet, due 10:02"), "{:?}", t.view().text);
    // 24 min after its time, 9 after the start: it still would.
    wait(&mut t.app, 18.0 * 60.0);
    assert_eq!(t.view().items[0], "Do not join");
    wait(&mut t.app, 90.0);
    let v = t.view();
    assert!(v.emphasis.is_empty(), "{:?}", v.emphasis);
    assert_eq!(v.status, "Its room is not open.");
    assert!(!t.says("by itself"));
    assert_eq!(v.items, ["Add to my calendar", "Back"]);
    let asked = t.host.asked();
    wait(&mut t.app, 300.0);
    let after = t.host.asked();
    assert!(
        (4..=7).contains(&(after.len() - asked.len())),
        "once a minute"
    );
    assert_eq!(after.last().unwrap().1, ROOM, "not counted as waiting");
    t.opens(false);
    t.stays("much too late");
    assert_eq!(t.view().items[0], "Join");
    done(&dir);
}

/// An odd answer or two (a proxy's error, a server that has just started)
/// shortly before the opening do not end the wait.
#[test]
fn an_odd_answer_does_not_end_the_wait() {
    let dir = temp("wait-odd");
    let mut t = test(&dir, 2 * MIN);
    t.open_card();
    let to_go = t.left() as f64;
    wait(&mut t.app, to_go - 4.0);
    let asked = t.host.asked().len();
    t.host.says(Said::NoSuchRoom);
    until(&mut t.app, "the odd answer", |w| {
        w.resource::<Hosted>().asked().len() > asked
    });
    frames(&mut t.app, 3);
    assert!(t.big().starts_with("Opens in"), "{}", t.big());
    assert_eq!(t.view().items[0], "Do not join");
    t.opens(false);
    wait(&mut t.app, 8.0);
    assert_eq!(t.joined(), 1);
    done(&dir);
}

/// The countdown is the server's: a computer three hours off, one whose
/// clock is put right meanwhile, and one that slept.
#[test]
fn the_servers_clock_counts() {
    let dir = temp("wait-clock");
    let mut t = test(&dir, 30 * MIN);
    t.app.world_mut().resource_mut::<Wrong>().0 = -3 * HOUR;
    t.open_card();
    let left = |t: &Test| (NOW + 30 * MIN - t.host.now()) / 1000;
    assert!((t.left() - left(&t)).abs() <= 1, "{}", t.big());
    assert!(t.says("opens 10:30"), "{:?}", t.view().text);
    t.app.world_mut().resource_mut::<Wrong>().0 = 0;
    wait(&mut t.app, 1.0);
    assert!((t.left() - left(&t)).abs() <= 1, "{}", t.big());
    // Twenty minutes asleep: right at once, and the server is asked.
    let asked = t.host.asked().len();
    t.host.0.lock().unwrap().now += 20 * MIN;
    frames(&mut t.app, 3);
    assert!((t.left() - left(&t)).abs() <= 1, "{}", t.big());
    assert!(t.left() < 600);
    assert!(t.host.asked().len() > asked);
    // Put back without a network: no sleep, the count goes on.
    t.host.says(Said::Nothing);
    t.rooms.now(Answer::Refused);
    t.app.world_mut().resource_mut::<Wrong>().0 = -2 * HOUR;
    wait(&mut t.app, 20.0);
    assert!((t.left() - left(&t)).abs() <= 1, "{}", t.big());
    let opens = NOW + 30 * MIN;
    t.plan(opens);
    // Asleep until long after the start: nobody waits any more.
    t.host.0.lock().unwrap().now += 2 * HOUR;
    t.opens(false);
    t.stays("long begun");
    assert_eq!(t.view().items[0], "Join");
    done(&dir);
}

/// An older server without the notice: nothing is promised, *Join* comes
/// with the open room.
#[test]
fn an_older_server_promises_nothing() {
    let dir = temp("wait-old");
    let mut t = test(&dir, 3 * MIN);
    t.host.says(Said::NoSuchRoom);
    t.open_card();
    wait(&mut t.app, 5.0);
    let v = t.view();
    assert_eq!(v.status, "You can join when its room is open.");
    assert!(v.emphasis.is_empty() && !t.says("by itself"));
    assert_eq!(v.items, ["Subscribe", "Add to my calendar", "Back"]);
    t.opens(false);
    t.stays("not told");
    assert_eq!(t.view().items[0], "Join");
    done(&dir);
}

/// The questions: once a minute long before, twice a minute in the last
/// hour, every two seconds in the last minute, each with the word that this
/// rider waits; none when no card is looked at.
#[test]
fn the_server_is_asked_more_often_near_the_opening() {
    let dir = temp("wait-asked");
    let mut t = test(&dir, 75 * MIN);
    t.open_card();
    let count = |t: &mut Test, s: f64| {
        let before = t.host.asked().len();
        wait(&mut t.app, s);
        t.host.asked().len() - before
    };
    let n = count(&mut t, 600.0);
    assert!((9..=11).contains(&n), "{n} in ten minutes long before");
    count(&mut t, 330.0);
    let n = count(&mut t, 600.0);
    assert!(
        (18..=23).contains(&n),
        "{n} in ten minutes of the last hour"
    );
    let to_go = (NOW + 75 * MIN - t.host.now()) as f64 / 1000.0;
    count(&mut t, to_go - 50.0);
    let n = count(&mut t, 40.0);
    assert!((15..=28).contains(&n), "{n} in 40 s of the last minute");
    let asked = t.host.asked();
    let token = asked[0].1.strip_prefix(&format!("{ROOM}&wait="));
    assert!(token.is_some_and(|k| k.len() == 16), "{asked:?}");
    assert!(asked.iter().all(|(_, u)| *u == asked[0].1), "one rider");
    // Not at even steps: many apps would ask in the same second.
    let gaps: std::collections::BTreeSet<i64> = asked.windows(2).map(|w| w[1].0 - w[0].0).collect();
    assert!(gaps.len() > 5, "{gaps:?}");
    queue(&mut t.app, Action::Show(Page::Room));
    assert_eq!(count(&mut t, 300.0), 0, "nobody looks at a card");
    done(&dir);
}

/// The card while it counts down, in the last seconds, stopped and offline:
/// whole in every window, from narrow to very wide. With the longest names
/// and offline only its last facts give way, never the count, what the card
/// will do and when the ride is.
#[test]
fn the_waiting_card_fits_every_window() {
    use ocw_render::menu::fitted_paragraphs;
    for long in [false, true] {
        let dir = temp(&format!("wait-fits-{long}"));
        let mut t = test(&dir, 59 * MIN);
        if long {
            let name = "The longest name anybody ever gave to a ride";
            let mut r = ride(7, name, NOW + 74 * MIN);
            (r["route"], r["world"], r["kind"]) = (name.into(), name.into(), name.into());
            t.host.rides(vec![r]);
            run(&mut t.app, &["planned.ask"]);
        }
        t.open_card();
        let fits = |t: &Test, what: &str, whole: bool| {
            let v = t.view();
            assert_eq!(v.emphasis.len(), 1, "{what}");
            // (One line: the panel has room for 20 letters of its size.)
            assert!(v.emphasis[0].chars().count() <= 20, "{:?}", v.emphasis);
            for aspect in [0.5, 1.0, 4.0 / 3.0, 16.0 / 9.0, 21.0 / 9.0, 32.0 / 9.0] {
                let n = fitted_paragraphs(&v, aspect);
                let least = if whole { v.text.len() } else { 3 };
                assert!(n >= least, "{what} {aspect}: {n} of {:?}", v.text);
            }
        };
        fits(&t, "counting", !long);
        queue(&mut t.app, Action::Confirm);
        assert_eq!(t.view().items[0], "Join when it opens");
        fits(&t, "stopped", !long);
        wait(&mut t.app, 1.0);
        queue(&mut t.app, Action::Confirm);
        t.host.says(Said::Nothing);
        t.rooms.now(Answer::Refused);
        wait(&mut t.app, 65.0);
        assert_eq!(t.view().items[..2], ["Do not join", "Try again"]);
        fits(&t, "offline", false);
        t.opens(false);
        until(&mut t.app, "the notice", |w| {
            w.resource::<MenuView>().emphasis == ["Joining in 3 s"]
        });
        fits(&t, "joining", !long);
        done(&dir);
    }
}
