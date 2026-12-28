//! The start room's *Planned rides* (spec 3.2.8 stage 7) as the rider meets
//! them: the calendar on the wall, the page, a day and a ride's card by
//! every device, the calendar file, *Join* once the ride's room is open, and
//! what is said without rides, without the network and by an older server.
//! Headless, with the desktop's plugins and a server from memory; the time
//! and the time zone are the test's.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use bevy::prelude::*;
use ocw_client::menu::model::{Action, Page};
use ocw_client::menu::open_rooms::key_of;
use ocw_client::menu::pages::Page as Sub;
use ocw_client::menu::planned_time::LocalZone;
use ocw_render::menu::{MenuPointerEvent, MenuView};
use ocw_render::wall_calendar::CalendarView;
use ocw_render::workshop::WorkshopView;
use ocw_sky::Zone;
use ocw_ui::menu::MenuState;
use ocw_ui::menu_walk::{Driver, Via};
use ocw_ui::planned::{PlannedSource, ServerRides};
use ocw_ui::rooms::{RoomsSource, TextInbox};
use ocw_ui::workshop::WorkshopState;
use ocw_ui::workshop::camera::View;
use serde_json::{Value, json};

use crate::open_rooms_tests::{Answer, camera, info, point, room, serve, wait};
use crate::room_list_tests::{frames, page, riding, to_the_list, until, view};
use crate::room_tests::{no_ride, run};
use crate::walk_tests::{app_with, temp};

pub(crate) const RIDES: &str = "https://rooms.invalid/id/rides.json";
pub(crate) const HOUR: i64 = 3_600_000;
/// Mon 28 Dec 2026, 10:00 in Berlin.
pub(crate) const NOW: i64 = 1_798_448_400_000;

/// The answers by URL, and what was asked.
type State = (HashMap<String, Result<(u16, String), String>>, Vec<String>);

/// The server's planned rides from memory; an address it does not know is
/// not answered with an error but a 404, one while it is `off` not at all.
#[derive(Clone, Default)]
struct Calendar(Arc<Mutex<State>>);

impl Calendar {
    fn says(&self, url: &str, status: u16, text: impl ToString) {
        let a = Ok((status, text.to_string()));
        self.0.lock().unwrap().0.insert(url.into(), a);
    }
    fn rides(&self, rides: Vec<Value>) {
        self.says(RIDES, 200, Value::from(rides));
    }
    /// It takes the question for `url` and says nothing.
    fn silent(&self, url: &str) {
        self.0
            .lock()
            .unwrap()
            .0
            .insert(url.into(), Err(SILENT.into()));
    }
    fn refuses(&self) {
        let no = Err("connection refused".into());
        self.0.lock().unwrap().0.insert(RIDES.into(), no);
    }
    fn asked(&self, url: &str) -> usize {
        let g = self.0.lock().unwrap();
        g.1.iter().filter(|u| *u == url).count()
    }
    fn all(&self) -> usize {
        self.0.lock().unwrap().1.len()
    }
}

const SILENT: &str = "silent";

#[derive(Resource)]
struct Clock(i64);

pub(crate) fn ride(id: i64, title: &str, starts: i64) -> Value {
    json!({"id": id, "title": title, "starts_at": starts / 1000, "world": "Liechtenstein",
        "route": "Vaduz – Malbun", "km": 13.3, "climb_m": 1148.0, "kind": "group",
        "join": format!("/ride/?together=1&room=ride-{id}")})
}

fn three() -> Vec<Value> {
    vec![
        ride(7, "Tuesday ride", NOW + 25 * HOUR),
        ride(8, "Evening spin", NOW + 8 * HOUR),
        ride(9, "New year's ride", NOW + 100 * HOUR),
    ]
}

/// The app's list of the start room, its planned rides from memory, its
/// clock in Berlin.
fn app(dir: &Path, rides: Vec<Value>) -> (App, Calendar) {
    let mut app = app_with(dir, &["--start-room"]);
    let cal = Calendar::default();
    cal.rides(rides);
    let c = cal.clone();
    app.insert_resource(Clock(NOW));
    let mut source = app.world().resource::<PlannedSource>().clone();
    source.fetch = Arc::new(move |url: String, inbox: TextInbox| {
        let mut g = c.0.lock().unwrap();
        // (With or without the word that somebody waits.)
        let url = url.split("&wait=").next().unwrap_or_default().to_owned();
        let a = g.0.get(&url).cloned();
        g.1.push(url);
        let a = a.unwrap_or(Ok((404, "no such ride".into())));
        let silent = matches!(&a, Err(e) if e == SILENT);
        *inbox.lock().unwrap() = (!silent).then_some(a);
    });
    source.now = Some(|w| w.resource::<Clock>().0);
    source.zone = Some(LocalZone::Named(Zone::get("Europe/Berlin").unwrap()));
    // The rooms first: with them the server's address changes, once.
    serve(&mut app, info(&[]));
    app.insert_resource(source);
    to_the_list(&mut app);
    (app, cal)
}

fn wall(app: &App) -> CalendarView {
    let v = app.world().resource::<WorkshopView>();
    v.calendar.clone().expect("the calendar on the wall")
}

pub(crate) fn second(app: &App, row: &str) -> String {
    let v = view(app);
    let i = v.items.iter().position(|i| i == row).expect("the row");
    v.list.as_ref().unwrap()[i].second.clone()
}

fn queue(app: &mut App, a: Action) {
    app.world_mut().resource_mut::<MenuState>().queue(a);
    frames(app, 4);
}

fn open_page(app: &mut App) {
    queue(app, Action::OpenSub(Sub::PlannedRides));
    assert_eq!(page(app), Some(Page::Sub(Sub::PlannedRides)));
}

/// By keys, gamepad and touch: from the list to a ride's card, its calendar
/// file in the rider's folder, back to its row, to the days and one of them.
#[test]
fn the_page_a_card_and_a_day_on_every_device() {
    for via in [Via::Keys, Via::Pad, Via::Touch] {
        let dir = temp(&format!("planned-devices-{via:?}"));
        let (mut app, cal) = app(&dir, three());
        assert_eq!(second(&app, "Planned rides"), "next: today 18:00");
        let mut hand = Driver::new(&mut app, via);
        assert!(hand.pick(&mut app, "Planned rides"));
        frames(&mut app, 2);
        let v = view(&app);
        assert_eq!(v.title, "Planned rides");
        assert_eq!(v.items[..2], ["Evening spin", "Tuesday ride"], "{via:?}");
        assert_eq!(v.status, "Your time (CET), updated 10:00");
        assert_eq!(camera(&app), Some(View::Planned));
        assert_eq!(v.companion.as_ref().unwrap().title, "Evening spin");
        assert!(hand.pick(&mut app, "Tuesday ride"), "{via:?}");
        frames(&mut app, 2);
        let v = view(&app);
        assert_eq!(v.title, "Tuesday ride");
        assert_eq!(v.items, ["Subscribe", "Add to my calendar", "Back"]);
        assert!(v.text[0].contains("Tue 11:00"), "{:?}", v.text);
        let list = v.companion.unwrap();
        assert!(list.left && list.rows[1].current, "{list:?}");
        // The server's own file is taken as it is.
        let file = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nDTSTART:20261229T100000Z\r\nX-SERVER:1\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        cal.says("https://rooms.invalid/id/rides/7.ics", 200, file);
        assert!(hand.pick(&mut app, "Add to my calendar"));
        frames(&mut app, 4);
        let saved = dir.join("home/OCW/Calendar/ocw-ride-7.ics");
        assert_eq!(std::fs::read_to_string(&saved).unwrap(), file, "{via:?}");
        let text = view(&app).text.concat();
        assert!(text.contains("~/OCW/Calendar/ocw-ride-7.ics"), "{text}");
        // Without one the app makes its own.
        cal.says("https://rooms.invalid/id/rides/7.ics", 404, "no");
        assert!(hand.pick(&mut app, "Add to my calendar"));
        frames(&mut app, 4);
        let own = std::fs::read_to_string(&saved).unwrap();
        assert!(own.contains("DTSTART:20261229T100000Z"), "{own}");
        assert!(own.contains("UID:ride-7@rooms.invalid"), "{own}");
        hand.back(&mut app);
        frames(&mut app, 2);
        let v = view(&app);
        assert_eq!(v.items[v.focused], "Tuesday ride", "{via:?}");
        assert!(hand.pick(&mut app, "Choose a day"), "{via:?}");
        frames(&mut app, 2);
        assert_eq!(
            view(&app).items,
            ["Mon 28 Dec", "Tue 29 Dec", "Fri 1 Jan", "Back"]
        );
        assert!(hand.pick(&mut app, "Fri 1 Jan"));
        frames(&mut app, 2);
        let v = view(&app);
        assert_eq!((v.title.as_str(), v.items.len()), ("Fri 1 Jan", 2));
        assert_eq!(wall(&app).sheet.title, "January 2027", "the calendar turns");
        for _ in 0..3 {
            hand.back(&mut app);
            frames(&mut app, 2);
        }
        assert_eq!(page(&app), Some(Page::Room), "{via:?}");
        assert_eq!(camera(&app), Some(View::Home));
        no_ride(&app);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// The calendar is the row: it lights up with it and opens the page. There a
/// marked day opens that day's rides, and the arrows turn the month as far
/// as there are rides. It is drawn anew only when what it says changes.
#[test]
fn the_calendar_on_the_wall() {
    let dir = temp("planned-wall");
    let (mut app, _cal) = app(&dir, three());
    let w = wall(&app);
    assert_eq!(w.sheet.title, "December 2026");
    assert_eq!(w.sheet.next[0].when, "today 18:00");
    assert_eq!(w.sheet.next[1].name, "Tuesday ride");
    assert!(!w.focused);
    wait(&mut app, 2.0);
    let v = view(&app);
    let on = |v: &MenuView| {
        let t = v.things.iter().find(|t| v.items[t.item] == "Planned rides");
        *t.expect("the calendar is pressed as its row")
    };
    let t = on(&v);
    let board = v.things.iter().find(|t| v.items[t.item] == "Open rooms");
    assert!(t.rect[2] < board.unwrap().rect[0], "left of the board");
    assert!(t.rect[0] > 0.3);
    queue(&mut app, Action::Hover(t.item));
    assert!(wall(&app).focused);
    // A minute goes by, and the same list comes again: nothing changes.
    let sheet = wall(&app).sheet;
    app.world_mut().resource_mut::<Clock>().0 += 60_000;
    wait(&mut app, 70.0);
    assert_eq!(wall(&app).sheet, sheet);
    point(&mut app, MenuPointerEvent::Click(t.item));
    assert_eq!(page(&app), Some(Page::Sub(Sub::PlannedRides)));
    assert!(wall(&app).sheet.next.is_empty(), "the month alone");
    wait(&mut app, 2.0);
    let v = view(&app);
    // 28, 29 December, 1 January and the arrow on; the first ride's day has
    // the ring.
    assert_eq!(v.spots.len(), 4, "{:?}", v.spots);
    let rings: Vec<bool> = v.spots.iter().map(|s| s.ring).collect();
    assert_eq!(rings, [true, false, false, false]);
    let inside = |r: [f32; 4]| r[0] > 0.5 && r[2] < 1.0 && r[1] > 0.0 && r[3] < 1.0;
    assert!(v.spots.iter().all(|s| inside(s.rect)), "{:?}", v.spots);
    // The ring lies on its day of the drawn sheet, in the paper's plane.
    let (day, sheet) = (v.spots[0].rect, wall(&app).sheet);
    let i = sheet.days.iter().position(|d| d.number == 28).unwrap();
    let r = ocw_render::wall_calendar::day_rect(&sheet, i).unwrap();
    let w = app.world().resource::<WorkshopView>();
    let pose = ocw_ui::workshop::camera::Pose {
        eye: w.eye,
        target: w.target,
        fov: w.fov_y,
    };
    let at = ocw_assets::workshop::layout(w.bikes.len()).wall_places()[2];
    let size = ocw_assets::workshop::room_board::face_size();
    let (x, y) = ((r[0] + r[2]) * 0.5 - 0.5, 0.5 - (r[1] + r[3]) * 0.5);
    let middle = at + Vec3::new(-x * size.x, y * size.y, -0.02);
    let aspect = app
        .world()
        .resource::<WorkshopState>()
        .scene
        .as_ref()
        .unwrap()
        .aspect;
    let n = pose.project(aspect, middle).unwrap();
    let (x, y) = ((n.x + 1.0) * 0.5, (1.0 - n.y) * 0.5);
    assert!((x - (day[0] + day[2]) * 0.5).abs() < 2e-3, "{x} {day:?}");
    assert!((y - (day[1] + day[3]) * 0.5).abs() < 2e-3, "{y} {day:?}");
    point(&mut app, MenuPointerEvent::Spot(3));
    let s = wall(&app).sheet;
    assert_eq!(
        (s.title.as_str(), s.arrows),
        ("January 2027", (true, false))
    );
    point(&mut app, MenuPointerEvent::Spot(1));
    assert_eq!(wall(&app).sheet.title, "December 2026");
    point(&mut app, MenuPointerEvent::Spot(1));
    let v = view(&app);
    assert_eq!(
        (v.title.as_str(), v.items[0].as_str()),
        ("Tue 29 Dec", "Tuesday ride")
    );
    queue(&mut app, Action::Back);
    assert_eq!(page(&app), Some(Page::Sub(Sub::PlannedRides)));
    queue(&mut app, Action::Back);
    wait(&mut app, 2.0);
    let v = view(&app);
    assert!(v.spots.is_empty());
    assert_eq!(on(&v), t);
    assert_eq!(wall(&app).sheet.next.len(), 2);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The rider's own clock: the same ride in Tokyo, and one after the clock
/// change; the row, the wall and the card say it.
#[test]
fn the_times_are_the_computers() {
    let dir = temp("planned-zones");
    let (mut app, _cal) = app(&dir, vec![ride(7, "Late ride", NOW + 13 * HOUR)]);
    assert_eq!(second(&app, "Planned rides"), "next: today 23:00");
    let tokyo = LocalZone::Named(Zone::get("Asia/Tokyo").unwrap());
    app.world_mut().resource_mut::<PlannedSource>().zone = Some(tokyo);
    app.world_mut().resource_mut::<Clock>().0 += 60_000;
    frames(&mut app, 4);
    assert_eq!(second(&app, "Planned rides"), "next: Tue 07:00");
    let marked = |app: &App| {
        let s = wall(app).sheet;
        let d = s.days.into_iter().find(|d| d.rides > 0).unwrap();
        (d.number, d.first)
    };
    assert_eq!(marked(&app), (29, "07:00".into()));
    queue(&mut app, Action::OpenSub(Sub::PlannedRide(key_of("7"))));
    let text = view(&app).text.concat();
    assert!(text.contains("(JST)"), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
    // Sat 27 Mar 2027, 18:00 CET: the ride is on Sunday at 10:00 CEST.
    let dir = temp("planned-change");
    let (mut app, cal) = self::app(&dir, Vec::new());
    app.world_mut().resource_mut::<Clock>().0 = 1_806_166_800_000;
    cal.rides(vec![ride(7, "Spring ride", 1_806_220_800_000)]);
    run(&mut app, &["planned.ask"]);
    queue(&mut app, Action::OpenSub(Sub::PlannedRide(key_of("7"))));
    let text = view(&app).text[0].replace('\n', "");
    assert!(
        text.contains("Sun 10:00") && text.contains("in 15 h"),
        "{text}"
    );
    assert!(text.contains("CEST"), "{text}");
    assert_eq!(marked(&app), (28, "10:00".into()));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The ride's room, for a rider who joins by hand: the card says when it
/// opens, then has *Join*, which comes under a resting finger and rides only
/// a moment later. (By itself: `planned_wait_tests`.)
#[test]
fn a_ride_is_joined_once_its_room_is_open() {
    for via in [Via::Keys, Via::Pad, Via::Touch] {
        let dir = temp(&format!("planned-join-{via:?}"));
        let (mut app, cal) = app(&dir, vec![ride(7, "Tuesday ride", NOW + HOUR)]);
        let wait_url = "https://rooms.invalid/join.json?room=ride-7";
        let opens = NOW + 45 * 60_000;
        let planned = json!({"room": "ride-7", "state": "planned", "now": NOW,
            "opens_at": opens, "starts_at": NOW + HOUR});
        cal.says(wait_url, 404, planned);
        let mut hand = Driver::new(&mut app, via);
        assert!(hand.pick(&mut app, "Planned rides"));
        assert!(hand.pick(&mut app, "Tuesday ride"));
        wait(&mut app, 2.0);
        let v = view(&app);
        let has = |v: &MenuView, line: &str| v.text.iter().any(|t| t.contains(line));
        assert!(has(&v, "Room    opens 10:45"), "{:?}", v.text);
        let rows = ["Do not join", "Subscribe", "Add to my calendar", "Back"];
        assert_eq!(v.items, rows);
        assert!(hand.pick(&mut app, "Do not join"), "{via:?}");
        frames(&mut app, 2);
        assert_eq!(view(&app).items[0], "Join when it opens");
        // It opens.
        app.world_mut().resource_mut::<Clock>().0 = opens;
        serve(&mut app, info(&[room("ride-7", "Tuesday ride", 3, false)]));
        for _ in 0..4000 {
            app.update();
            if view(&app).items[0] == "Join" {
                break;
            }
        }
        let v = view(&app);
        assert_eq!(v.items, ["Join", "Add to my calendar", "Back"], "{via:?}");
        assert!(v.list.as_ref().unwrap()[0].mark);
        hand.select(&mut app, 0);
        frames(&mut app, 3);
        assert!(
            matches!(page(&app), Some(Page::Sub(Sub::PlannedRide(_)))),
            "{via:?}: it rides by accident"
        );
        until(&mut app, "the room in the list", |w| {
            let v = w.resource::<MenuView>();
            v.text[1].ends_with("open now, 3 riders")
        });
        frames(&mut app, 40);
        hand.select(&mut app, 0);
        frames(&mut app, 3);
        assert_eq!(page(&app), Some(Page::LoadingRide), "{via:?}");
        run(&mut app, &["ride.cancel"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Nothing planned, an older server, one that talks nonsense, none that
/// answers, and the server switched off: each says so with a way on, and the
/// calendar is the month.
#[test]
fn without_rides_the_page_says_why() {
    let dir = temp("planned-none");
    let (mut app, cal) = app(&dir, Vec::new());
    assert_eq!(second(&app, "Planned rides"), "none planned");
    assert_eq!(wall(&app).sheet.lines(), ["December 2026"]);
    open_page(&mut app);
    let v = view(&app);
    assert_eq!(v.status, "No rides planned yet.");
    assert_eq!(v.items, ["Open rooms", "Back"]);
    let ask = |app: &mut App| {
        run(app, &["planned.ask"]);
        frames(app, 4);
    };
    cal.says(RIDES, 404, "not found");
    ask(&mut app);
    let v = view(&app);
    assert_eq!(v.status, "This server has no planned rides to show.");
    assert_eq!(v.items, ["Open rooms", "Back"]);
    cal.rides(three());
    ask(&mut app);
    assert_eq!(view(&app).items[0], "Evening spin");
    cal.says(RIDES, 200, "<html>hello</html>");
    ask(&mut app);
    assert!(view(&app).status.starts_with("The server's answer cannot"));
    cal.refuses();
    app.world_mut().resource_mut::<Clock>().0 += 5 * 60_000;
    ask(&mut app);
    let v = view(&app);
    assert_eq!(v.status, "Cannot reach the server. Its list of 10:00.");
    assert_eq!(v.items[..2], ["Try again", "Evening spin"]);
    assert!(v.list.as_ref().unwrap()[1].grey);
    // *Try again*, by hand.
    cal.rides(three());
    queue(&mut app, Action::Click(0));
    frames(&mut app, 4);
    assert_eq!(view(&app).items[0], "Evening spin");
    // Off: nothing is asked any more, nothing of the server is left.
    run(&mut app, &["set net.public_server off"]);
    frames(&mut app, 4);
    let before = cal.all();
    wait(&mut app, 200.0);
    let v = view(&app);
    assert_eq!(cal.all(), before);
    assert!(v.status.contains("switched off"), "{}", v.status);
    assert_eq!(v.items, ["Open rooms", "Back"]);
    queue(&mut app, Action::Show(Page::Room));
    assert_eq!(second(&app, "Planned rides"), "public server is off");
    no_ride(&app);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The last list is there at a start without the network, with its time.
#[test]
fn the_last_list_is_kept_for_a_start_offline() {
    let dir = temp("planned-kept");
    let (mut app, _cal) = app(&dir, three());
    // It is written on a thread.
    until(&mut app, "the kept list", |w| {
        (w.resource::<PlannedSource>().kept)(w).is_some()
    });
    let kept = (app.world().resource::<PlannedSource>().kept)(app.world());
    assert!(kept.unwrap().contains("Tuesday ride"));
    drop(app);
    let mut app = app_with(&dir, &["--start-room"]);
    let mut source = app.world().resource::<PlannedSource>().clone();
    app.insert_resource(Clock(NOW + 20 * HOUR));
    source.now = Some(|w| w.resource::<Clock>().0);
    source.zone = Some(LocalZone::Named(Zone::get("Europe/Berlin").unwrap()));
    serve(&mut app, Answer::Refused);
    app.insert_resource(source);
    to_the_list(&mut app);
    open_page(&mut app);
    wait(&mut app, 1.0);
    let v = view(&app);
    assert_eq!(
        v.status,
        "Cannot reach the server. Its list of Mon 28 Dec, 10:00."
    );
    assert!(
        v.items.contains(&"Tuesday ride".to_owned()),
        "{:?}",
        v.items
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Every 60 s at the wall, every 30 s on the page, never in a ride.
#[test]
fn the_calendar_is_asked_in_time_and_never_in_a_ride() {
    let dir = temp("planned-refresh");
    let (mut app, cal) = app(&dir, Vec::new());
    let asked = |cal: &Calendar| cal.asked(RIDES);
    let start = asked(&cal);
    wait(&mut app, 180.0);
    assert_eq!(asked(&cal) - start, 3, "every 60 s");
    open_page(&mut app);
    let before = asked(&cal);
    wait(&mut app, 95.0);
    assert_eq!(asked(&cal) - before, 3, "every 30 s");
    run(&mut app, &["ride.switch --route hills"]);
    until(&mut app, "the ride", riding);
    let before = cal.all();
    wait(&mut app, 200.0);
    assert_eq!(cal.all(), before, "in a ride");
    let _ = std::fs::remove_dir_all(&dir);
    // Less often while the server does not answer: after 60, 120, 240 s.
    let dir = temp("planned-backoff");
    let (mut app, cal) = self::app(&dir, three());
    open_page(&mut app);
    cal.refuses();
    run(&mut app, &["planned.ask"]);
    let before = asked(&cal);
    wait(&mut app, 430.0);
    assert_eq!(asked(&cal) - before, 3, "less often");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Regression (review of stage 7): the card of a ride whose calendar file
/// was saved said "Saved" though the server had moved the ride since, and
/// also when it was gone.
#[test]
fn a_saved_ride_is_moved_and_goes() {
    let dir = temp("planned-saved-moved");
    let (mut app, cal) = app(&dir, vec![ride(7, "Tuesday ride", NOW + 25 * HOUR)]);
    open_page(&mut app);
    queue(&mut app, Action::OpenSub(Sub::PlannedRide(key_of("7"))));
    let file = dir.join("home/OCW/Calendar/ocw-ride-7.ics");
    let add = |app: &mut App| {
        run(app, &[&format!("planned.file {}", key_of("7"))]);
        frames(app, 4);
        assert!(view(app).status.starts_with("Saved."));
        std::fs::read_to_string(&file).unwrap()
    };
    assert!(add(&mut app).contains("DTSTART:20261229T100000Z"));
    cal.rides(vec![ride(7, "Tuesday ride", NOW + 28 * HOUR)]);
    run(&mut app, &["planned.ask"]);
    frames(&mut app, 4);
    let v = view(&app);
    assert_eq!(v.status, "New time: it was Tue 11:00.");
    assert!(v.text[0].contains("Tue 14:00"), "{:?}", v.text);
    assert_eq!(v.text[1], "Add it again for the new time.");
    assert!(add(&mut app).contains("DTSTART:20261229T130000Z"));
    cal.rides(Vec::new());
    run(&mut app, &["planned.ask"]);
    frames(&mut app, 4);
    let v = view(&app);
    assert_eq!(v.status, "This ride is no longer planned.");
    assert_eq!(v.items, ["Back"]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The server takes the question for its calendar file and says nothing:
/// after 6 s the app saves its own.
#[test]
fn a_silent_server_does_not_hold_up_the_calendar_file() {
    let dir = temp("planned-file-silent");
    let (mut app, cal) = app(&dir, three());
    open_page(&mut app);
    cal.silent("https://rooms.invalid/id/rides/7.ics");
    run(&mut app, &[&format!("planned.file {}", key_of("7"))]);
    let file = dir.join("home/OCW/Calendar/ocw-ride-7.ics");
    wait(&mut app, 5.0);
    assert!(!file.exists(), "the server's file is waited for");
    wait(&mut app, 2.0);
    let own = std::fs::read_to_string(&file).expect("the app's own file");
    assert!(own.contains("UID:ride-7@rooms.invalid"), "{own}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The list kept from an earlier run is another server's after
/// `net.public_server` changed: it is not shown.
#[test]
fn a_kept_list_is_shown_for_its_own_server_only() {
    for (server, rides) in [("rooms.invalid", 3), ("other.invalid", 0)] {
        let dir = temp(&format!("planned-kept-{server}"));
        let mut app = app_with(&dir, &["--start-room"]);
        let mut source = app.world().resource::<PlannedSource>().clone();
        app.insert_resource(Clock(NOW));
        source.now = Some(|w| w.resource::<Clock>().0);
        source.fetch = Arc::new(|_, inbox: TextInbox| {
            *inbox.lock().unwrap() = Some(Err("connection refused".into()));
        });
        source.kept = |_| {
            let list = Value::from(three()).to_string();
            let at = "https://rooms.invalid/join.json";
            Some(json!({"server": at, "at": NOW, "list": list}).to_string())
        };
        serve(&mut app, Answer::Refused);
        let mut rooms = app.world().resource::<RoomsSource>().clone();
        rooms.url = Arc::new(move |_| Some(format!("https://{server}/join.json")));
        app.insert_resource(rooms);
        app.insert_resource(source);
        to_the_list(&mut app);
        open_page(&mut app);
        let shown = app.world().resource::<ServerRides>().0.rides().len();
        assert_eq!(shown, rides, "{server}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Narrower than 1.25:1 the list lies over the calendar: it is not drawn
/// behind the page and none of its days takes a press.
#[test]
fn a_narrow_window_has_the_list_alone() {
    use ocw_render::wall_calendar::Calendar as OnWall;
    for (size, wide) in [((1440, 1080), true), ((900, 1080), false)] {
        let dir = temp(&format!("planned-narrow-{wide}"));
        let (mut app, _cal) = app(&dir, three());
        app.world_mut().spawn((OnWall, Visibility::default()));
        let window = Window {
            resolution: size.into(),
            ..default()
        };
        app.world_mut().spawn((window, bevy::window::PrimaryWindow));
        open_page(&mut app);
        wait(&mut app, 2.0);
        assert_eq!(!view(&app).spots.is_empty(), wide);
        let mut q = app
            .world_mut()
            .query_filtered::<&Visibility, With<OnWall>>();
        let hidden = q.iter(app.world()).all(|v| *v == Visibility::Hidden);
        assert_eq!(hidden, !wide);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// 200 rides with the longest names, and the longest card: every page is
/// whole in every window, a narrow one too, where the list stands alone. Only
/// the longest card leaves out its last facts, never what comes first.
#[test]
fn many_rides_fit_every_window() {
    use ocw_render::menu::{PANEL_MAX_VH, fitted_paragraphs, page_height_vh};
    let dir = temp("planned-many");
    let long = "The longest name anybody ever gave to a ride";
    let rides = (0..200)
        .map(|i| {
            let mut r = ride(i, &format!("{i} {long}"), NOW + (i + 1) * 5 * HOUR);
            (r["route"], r["world"], r["kind"]) = (long.into(), long.into(), long.into());
            r
        })
        .collect();
    let (mut app, _cal) = app(&dir, rides);
    let fits = |app: &App| {
        let v = view(app);
        assert!(v.items.len() <= 7, "{:?}", v.items);
        for aspect in [0.5, 1.0, 4.0 / 3.0, 16.0 / 9.0, 32.0 / 9.0] {
            let n = fitted_paragraphs(&v, aspect);
            let least = if aspect < 1.0 {
                3
            } else {
                v.text.len().saturating_sub(2)
            };
            assert!(
                v.text.len() < 2 || n >= least,
                "{} {aspect}: {n} of {:?}",
                v.title,
                v.text
            );
            let h = page_height_vh(&v, aspect, n);
            assert!(h <= PANEL_MAX_VH, "{} {aspect}: {h} vh", v.title);
        }
    };
    open_page(&mut app);
    fits(&app);
    let v = view(&app);
    assert_eq!(v.items[0], "Choose a day");
    assert!(v.items[v.focused].starts_with("0 The longest"));
    let card = Sub::PlannedRide(key_of("3"));
    for p in [Sub::PlannedDays, Sub::PlannedDay(20_815), card] {
        queue(&mut app, Action::OpenSub(p));
        fits(&app);
    }
    run(&mut app, &[&format!("planned.file {}", key_of("3"))]);
    frames(&mut app, 4);
    assert!(view(&app).status.starts_with("Saved."));
    fits(&app);
    let _ = std::fs::remove_dir_all(&dir);
}
