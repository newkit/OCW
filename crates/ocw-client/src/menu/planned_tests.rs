//! The planned rides' pages, words and calendar without an app (spec 3.2.8
//! stage 7).

use super::*;
use crate::menu::model::{Action, Menu, Page as MenuPage};
use crate::public::JoinInfo;
use ocw_sky::zone::Zone;
use serde_json::{Value, json};

const HOUR: i64 = 3_600_000;
/// Mon 28 Dec 2026, 09:00 UTC.
const NOW: i64 = 1_798_448_400_000;

/// A ride `h` hours from now.
fn ride(id: i64, title: &str, h: i64) -> Value {
    json!({"id": id, "title": title, "starts_at": (NOW + h * HOUR) / 1000,
        "world": "Liechtenstein", "route": "Vaduz – Malbun", "km": 13.3, "climb_m": 1148.0,
        "kind": "group", "join": format!("/ride/?together=1&room=ride-{id}")})
}

fn berlin() -> LocalZone {
    LocalZone::Named(Zone::get("Europe/Berlin").unwrap())
}

fn empty() -> Planned {
    Planned {
        now: NOW,
        zone: berlin(),
        can_file: true,
        ..Planned::default()
    }
}

fn of(rides: Vec<Value>) -> Planned {
    let mut p = empty();
    p.update(parse(&Value::from(rides).to_string()).unwrap());
    p
}

fn key(id: i64) -> u32 {
    key_of(&id.to_string())
}

/// The server's open rooms.
fn rooms(open: &[(&str, usize, bool)]) -> OpenRooms {
    let list: Vec<Value> = open
        .iter()
        .map(|(id, n, full)| {
            json!({"id": id, "title": "Any", "state": "open", "riders": n, "full": full,
                "any_start": true, "start": {"lat": 47.1, "lon": 9.5, "name": "Vaduz"}})
        })
        .collect();
    let v = json!({"webtransport": "https://203.0.113.7:47801",
        "cert_hashes": ["ab".repeat(32)], "rooms": list});
    let mut o = OpenRooms::default();
    o.update(&JoinInfo::parse(&v.to_string()).unwrap(), "10:00".into());
    o
}

fn labels(p: &Planned, page: Page) -> Vec<String> {
    p.rows(page).into_iter().map(|r| r.label).collect()
}

fn seconds(p: &Planned, page: Page) -> Vec<String> {
    let rows = p.rows(page);
    rows.iter().map(|r| p.look(page, r).second).collect()
}

/// The list, soonest first, the card, the row and the wall of three rides,
/// in the computer's time.
#[test]
fn the_rides_on_every_place() {
    let p = of(vec![
        ride(9, "New year's ride", 100),
        ride(7, "Tuesday ride", 25),
        ride(8, "Evening spin", 8),
    ]);
    let list = Page::PlannedRides;
    assert_eq!(
        labels(&p, list),
        [
            "Evening spin",
            "Tuesday ride",
            "New year's ride",
            CHOOSE_DAY
        ]
    );
    assert_eq!(
        seconds(&p, list),
        [
            "today 18:00, in 8 h",
            "Tue 11:00, in 25 h",
            "Fri 14:00, in 4 days",
            "the days with rides"
        ]
    );
    assert_eq!(p.status(), "Your time (CET), updated 10:00");
    assert_eq!(
        p.card(key(7)),
        [
            "Start   Tue 11:00, your time\n        (CET), in 25 h",
            "Where   Liechtenstein",
            "Route   Vaduz – Malbun",
            "Length  13.3 km, 1148 m up",
            "Kind    Group ride",
        ]
    );
    assert_eq!(labels(&p, Page::PlannedRide(key(7))), [TO_CALENDAR]);
    assert_eq!(p.card_status(key(7)), "You can join when its room is open.");
    assert_eq!(p.summary(), "next: today 18:00");
    assert_eq!(
        labels(&p, Page::PlannedDays),
        ["Mon 28 Dec", "Tue 29 Dec", "Fri 1 Jan"]
    );
    assert_eq!(seconds(&p, Page::PlannedDays)[0], "1 ride, 18:00");
    let friday = i32::try_from(p.day_of(key(9)).unwrap()).unwrap();
    assert_eq!(labels(&p, Page::PlannedDay(friday)), ["New year's ride"]);
    assert_eq!(p.day_title(friday), "Fri 1 Jan");
    assert_eq!(
        p.sheet(None).lines(),
        [
            "December 2026",
            "28: 18:00",
            "29: 11:00",
            "1: 14:00",
            "today 18:00 Evening spin",
            "Tue 11:00 Tuesday ride"
        ]
    );
    // Beside the page a month alone; to January and no further.
    let s = p.sheet(Some((2026, 12)));
    assert!(s.next.is_empty() && s.arrows == (false, true));
    assert_eq!(p.months(), ((2026, 12), (2027, 1)));
    assert_eq!(p.month(None, 1), (2027, 1));
    assert_eq!(p.month(None, -12), (2025, 12));
}

/// The same list read in two time zones: another clock, another day on the
/// calendar and in the list of days, the same hours to go.
#[test]
fn two_time_zones() {
    let mut p = of(vec![ride(7, "Late ride", 13)]);
    let marked = |p: &Planned| {
        let s = p.sheet(None);
        let d = s.days.iter().find(|d| d.rides > 0).unwrap();
        (d.number, d.first.clone())
    };
    assert!(p.card(key(7))[0].contains("today 23:00, your time\n        (CET), in 13 h"));
    assert_eq!(marked(&p), (28, "23:00".into()));
    p.zone = LocalZone::Named(Zone::get("Asia/Tokyo").unwrap());
    assert!(p.card(key(7))[0].contains("Tue 07:00, your time\n        (JST), in 13 h"));
    assert_eq!(marked(&p), (29, "07:00".into()));
    assert_eq!(p.summary(), "next: Tue 07:00");
}

/// Planned in winter for a day after the spring change: the clock of that
/// day, on its day.
#[test]
fn a_clock_change_between_now_and_the_ride() {
    let mut p = empty();
    // Fri 26 Mar 2027, 18:00 CET; the ride: Mon 29 Mar, 10:00 CEST.
    p.now = 1_806_080_400_000;
    let mut r = ride(7, "Spring ride", 0);
    r["starts_at"] = 1_806_307_200.into();
    p.update(parse(&json!([r]).to_string()).unwrap());
    assert_eq!(p.summary(), "next: Mon 10:00");
    assert!(
        p.card(key(7))[0].contains("(CEST), in 3 days"),
        "{:?}",
        p.card(key(7))
    );
    let s = p.sheet(None);
    let d = s.days.iter().find(|d| d.rides > 0).unwrap();
    assert_eq!((d.number, d.first.as_str()), (29, "10:00"));
}

/// A ride's room: when it opens as the server says it, and *Join* – the way
/// of every room – only once it is open and has a place.
#[test]
fn the_card_joins_the_open_room() {
    let mut p = of(vec![ride(7, "Tuesday ride", 2)]);
    let card = Page::PlannedRide(key(7));
    let wanted = p.room_wanted(key(7)).unwrap().to_owned();
    assert_eq!(wanted, "ride-7");
    let answer = json!({"room": "ride-7", "state": "planned", "now": NOW,
        "opens_at": NOW + 105 * 60_000, "starts_at": NOW + 2 * HOUR});
    p.room_said(
        key(7),
        &Reply::from_http(404, &answer.to_string(), "ride-7"),
        false,
    );
    assert_eq!(
        p.card(key(7))[1],
        "Room    opens 11:45, in 1 h 45\n        min"
    );
    // An old server's plain "no such room" says nothing.
    let mut old = of(vec![ride(7, "Tuesday ride", 2)]);
    old.room_said(
        key(7),
        &Reply::from_http(404, "no such room", "ride-7"),
        false,
    );
    assert!(!old.card(key(7)).iter().any(|l| l.starts_with("Room")));
    p.rooms = rooms(&[("ride-7", 3, false)]);
    assert!(p.room_wanted(key(7)).is_none());
    assert_eq!(labels(&p, card), [open_rooms::JOIN, TO_CALENDAR]);
    let join = &p.rows(card)[0];
    assert_eq!(join.confirm, Some(Activate::Run("room.join ride-7".into())));
    assert!(p.look(card, join).mark);
    assert!(crate::menu::room::starts_ride("room.join ride-7"));
    assert_eq!(p.card_status(key(7)), "");
    assert_eq!(p.card(key(7))[1], "Room    open now, 3 riders");
    assert_eq!(p.summary(), "open now: join it");
    assert_eq!(p.sheet(None).lines()[2], "open now Tuesday ride");
    // Full: it says so.
    p.rooms = rooms(&[("ride-7", 40, true)]);
    assert_eq!(labels(&p, card), [TO_CALENDAR]);
    assert_eq!(p.card_status(key(7)), "Its room is full.");
}

/// Nothing planned: it says so, with the way to the open rooms; the calendar
/// is the month.
#[test]
fn nothing_planned() {
    let p = of(Vec::new());
    assert_eq!(p.status(), "No rides planned yet.");
    assert_eq!(p.summary(), "none planned");
    let rows = p.rows(Page::PlannedRides);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].confirm, Some(Activate::Open(Page::OpenRooms)));
    let s = p.sheet(None);
    assert_eq!(s.lines(), ["December 2026"]);
    assert_eq!(s.days.iter().filter(|d| d.today).count(), 1);
    assert_eq!(s.days.len(), 35);
}

/// Offline the last list stays with its time and *Try again*, nobody can
/// join; an answer that is no list says that; a list of yesterday's run is
/// shown until the server answers.
#[test]
fn offline_and_nonsense() {
    let mut p = of(vec![ride(7, "Tuesday ride", 25)]);
    p.rooms = rooms(&[("ride-7", 3, false)]);
    p.rooms.no_answer();
    p.now += 20 * 60_000;
    p.no_answer(false);
    assert_eq!(p.status(), "Cannot reach the server. Its list of 10:00.");
    let list = Page::PlannedRides;
    assert_eq!(labels(&p, list), [open_rooms::TRY_AGAIN, "Tuesday ride"]);
    assert!(p.look(list, &p.rows(list)[1]).grey);
    let card = Page::PlannedRide(key(7));
    assert_eq!(labels(&p, card), [open_rooms::TRY_AGAIN, TO_CALENDAR]);
    assert_eq!(p.summary(), "server not reached");
    assert_eq!(p.sheet(None).note, "server not reached");
    p.try_again();
    assert_eq!(p.status(), "Asking the server …");
    p.no_answer(true);
    assert!(
        p.status()
            .starts_with("The server's answer cannot be read.")
    );
    let mut p = empty();
    p.no_answer(false);
    assert_eq!(p.status(), "Cannot reach the server.");
    assert_eq!(labels(&p, list), [open_rooms::TRY_AGAIN, "Open rooms"]);
    let mut p = empty();
    p.kept(of(vec![ride(7, "Tuesday ride", 25)]).rides, NOW - 24 * HOUR);
    assert_eq!(p.status(), "Asking the server …");
    p.no_answer(false);
    assert_eq!(
        p.status(),
        "Cannot reach the server. Its list of Sun 27 Dec, 10:00."
    );
    for bad in ["", "<html>hello</html>", "{}", "3", "[1, null, {}]", "null"] {
        assert!(parse(bad).is_err(), "{bad}");
    }
    assert_eq!(parse("[]"), Ok(Vec::new()));
}

/// An older server without the list, and none at all.
#[test]
fn an_older_server_and_a_switched_off_one() {
    let mut p = of(vec![ride(7, "Tuesday ride", 25)]);
    p.no_calendar();
    assert_eq!(p.status(), "This server has no planned rides to show.");
    assert_eq!(p.summary(), "none on this server");
    assert_eq!(labels(&p, Page::PlannedRides), ["Open rooms"]);
    p.reset(false);
    assert_eq!(
        p.status(),
        "The public server is switched off in the settings."
    );
    assert_eq!(p.summary(), "public server is off");
    p.no_answer(false);
    assert_eq!(p.known, Known::Off, "a late answer changes nothing");
    assert_eq!(p.sheet(None).lines(), ["December 2026"]);
    // A server that sends only a name and a start: nothing is made up.
    let p = of(vec![
        json!({"id": 3, "title": "Bare ride", "starts_at": NOW / 1000 + 7200}),
    ]);
    let card = p.card(key(3));
    assert_eq!(card.len(), 1, "{card:?}");
    let mut free = ride(4, "Free ride", 2);
    (free["route"], free["km"], free["climb_m"]) = (Value::Null, Value::Null, Value::Null);
    let card = of(vec![free]).card(key(4));
    assert!(card.contains(&"Ride    a free ride, any road".to_owned()));
    assert!(!card.iter().any(|l| l.starts_with("Length")));
}

/// The server moves a ride, cancels one, one begins, one is long over.
#[test]
fn moved_cancelled_begun_and_over() {
    let mut p = of(vec![
        ride(7, "Tuesday ride", 25),
        ride(8, "Evening spin", 8),
    ]);
    p.update(parse(&json!([ride(7, "Tuesday ride", 27)]).to_string()).unwrap());
    assert_eq!(p.card_status(key(7)), "New time: it was Tue 11:00.");
    // It is said until it moves again, not only until the next answer.
    p.update(parse(&json!([ride(7, "Tuesday ride", 27)]).to_string()).unwrap());
    assert_eq!(p.card_status(key(7)), "New time: it was Tue 11:00.");
    // The other one is gone; its card is still open.
    assert_eq!(p.card_title(key(8)), "Evening spin");
    assert_eq!(p.card_status(key(8)), "This ride is no longer planned.");
    assert!(p.rows(Page::PlannedRide(key(8))).is_empty());
    let gone = json!({"room": "ride-7", "state": "cancelled", "now": NOW});
    p.room_said(
        key(7),
        &Reply::from_http(404, &gone.to_string(), "ride-7"),
        false,
    );
    assert_eq!(p.card_status(key(7)), "This ride is cancelled.");
    assert!(p.rows(Page::PlannedRide(key(7))).is_empty());
    // One that vanished is asked for: its room may say why.
    assert_eq!(p.room_wanted(key(8)), Some("ride-8"));
    let gone = json!({"room": "ride-8", "state": "cancelled", "now": NOW});
    p.room_said(
        key(8),
        &Reply::from_http(404, &gone.to_string(), "ride-8"),
        false,
    );
    assert_eq!(p.card_status(key(8)), "This ride is cancelled.");
    assert!(p.room_wanted(key(8)).is_none(), "nothing left to ask");
    // Begun without an open room: after the others, never "next".
    let mut p = of(vec![
        ride(1, "Begun", -1),
        ride(2, "Later", 5),
        ride(3, "Old", -30),
    ]);
    p.rooms = rooms(&[]);
    p.sort();
    assert_eq!(labels(&p, Page::PlannedRides)[..2], ["Later", "Begun"]);
    assert_eq!(seconds(&p, Page::PlannedRides)[1], "started 1 h ago");
    assert_eq!(p.card_status(key(1)), "Its room is not open.");
    assert_eq!(p.summary(), "next: today 15:00");
    assert_eq!(p.sheet(None).next.len(), 1);
    assert!(p.find(key(3)).is_none());
    // While its room is open it is first.
    p.rooms = rooms(&[("ride-1", 0, false)]);
    p.sort();
    assert_eq!(labels(&p, Page::PlannedRides)[0], "Begun");
    assert_eq!(seconds(&p, Page::PlannedRides)[0], "open now, be the first");
    // The time goes on: the next minute has no ride left.
    let mut p = of(vec![ride(2, "Later", 5)]);
    p.now += 6 * HOUR;
    p.rooms = rooms(&[]);
    p.sort();
    assert_eq!(p.summary(), "none planned");
}

/// Regression (review of stage 7): "Saved" stood on the card whatever
/// happened to the ride after it. Moved, gone and cancelled win.
#[test]
fn a_saved_ride_that_changes_says_so() {
    let mut p = of(vec![ride(7, "Tuesday ride", 25), ride(8, "Other", 30)]);
    let to = |p: &mut Planned, list: Vec<Value>| {
        p.update(parse(&Value::from(list).to_string()).unwrap());
    };
    let path = || Ok("~/OCW/Calendar/ocw-ride-7.ics".into());
    p.file_went(key(7), NOW + 25 * HOUR, path());
    to(&mut p, vec![ride(7, "Tuesday ride", 25)]);
    assert!(p.card_status(key(7)).starts_with("Saved."));
    to(&mut p, vec![ride(7, "Tuesday ride", 28)]);
    assert_eq!(p.card_status(key(7)), "New time: it was Tue 11:00.");
    let card = p.card(key(7));
    assert_eq!(card[1], "Add it again for the new time.");
    assert!(!card.concat().contains(".ics"), "{card:?}");
    // Added again.
    p.file_went(key(7), NOW + 28 * HOUR, path());
    assert!(p.card_status(key(7)).starts_with("Saved."));
    let said = |p: &mut Planned, state: &str| {
        let a = json!({"room": "ride-7", "state": state, "now": NOW});
        p.room_said(
            key(7),
            &Reply::from_http(404, &a.to_string(), "ride-7"),
            false,
        );
    };
    said(&mut p, "cancelled");
    assert_eq!(p.card_status(key(7)), "This ride is cancelled.");
    said(&mut p, "planned");
    to(&mut p, vec![ride(8, "Other", 30)]);
    assert_eq!(p.card_status(key(7)), "This ride is no longer planned.");
}

/// Regression (review of stage 7): what the server's words for a ride's room
/// mean. One that could not be opened is not cancelled, one that has ended
/// is not only "not open"; a new start makes the old answer worthless.
#[test]
fn the_words_of_a_rides_room() {
    let mut p = of(vec![ride(7, "Tuesday ride", 25)]);
    for (state, says) in [
        ("cancelled", "This ride is cancelled."),
        ("failed", "Its room could not be opened."),
        ("ended", "This ride is over."),
    ] {
        let a = json!({"room": "ride-7", "state": state, "now": NOW});
        p.room_said(
            key(7),
            &Reply::from_http(404, &a.to_string(), "ride-7"),
            false,
        );
        assert_eq!(p.card_status(key(7)), says);
        assert!(p.rows(Page::PlannedRide(key(7))).is_empty(), "{state}");
    }
    p.update(parse(&json!([ride(7, "Tuesday ride", 26)]).to_string()).unwrap());
    assert_eq!(p.card_status(key(7)), "New time: it was Tue 11:00.");
    assert_eq!(labels(&p, Page::PlannedRide(key(7))), [TO_CALENDAR]);
}

/// Regression (review of stage 7): a full room was "open now: join it" in
/// the list's row; a begun ride's room "not open" while the list of open
/// rooms was not known.
#[test]
fn full_rooms_and_unknown_ones() {
    let mut p = of(vec![ride(7, "Tuesday ride", 0), ride(8, "Later", 5)]);
    p.rooms = rooms(&[("ride-7", 40, true)]);
    assert_eq!(p.summary(), "open now, but full");
    // Five minutes later, the rooms not known.
    p.now += 5 * 60_000;
    p.rooms = OpenRooms::default();
    p.sort();
    let list = Page::PlannedRides;
    assert_eq!(labels(&p, list)[..2], ["Tuesday ride", "Later"]);
    assert!(!p.look(list, &p.rows(list)[0]).grey);
    assert_eq!(p.card_status(key(7)), "Asking if its room is open …");
    assert_eq!(p.summary(), "next: today 15:00");
    p.rooms.no_answer();
    assert_eq!(
        p.card_status(key(7)),
        "It is not known if its room is open."
    );
    p.update(parse(&json!([ride(7, "Tuesday ride", 0)]).to_string()).unwrap());
    assert_eq!(p.summary(), "started 5 min ago");
    p.rooms = rooms(&[]);
    p.sort();
    assert_eq!(p.card_status(key(7)), "Its room is not open.");
    assert_eq!(p.summary(), "none planned");
}

/// The last ride of an open day goes while others stay: the day says so.
#[test]
fn a_day_that_became_empty() {
    let mut p = of(vec![ride(7, "Tuesday ride", 25), ride(8, "Later", 80)]);
    let day = Page::PlannedDay(i32::try_from(p.day_of(key(7)).unwrap()).unwrap());
    assert!(p.page_status(day).starts_with("Your time"));
    p.update(parse(&json!([ride(8, "Later", 80)]).to_string()).unwrap());
    assert!(p.rows(day).is_empty());
    assert_eq!(p.page_status(day), "No rides on this day any more.");
    assert!(p.page_status(Page::PlannedRides).starts_with("Your time"));
}

/// Names of any length and script, 200 rides, a day full of them: every line
/// in its place.
#[test]
fn a_servers_names_and_numbers_break_nothing() {
    let names = [
        "W".repeat(5000),
        "東京サイクリング".into(),
        "\u{202e}\u{0}\n\t".into(),
        "<b>Host a ride</b>\nBack".into(),
    ];
    let mut list: Vec<Value> = (0..200)
        .map(|i| ride(i, &names[i as usize % 4], i / 3))
        .collect();
    list.push(json!({"id": -4, "starts_at": NOW / 1000}));
    list.push(json!({"id": 900, "starts_at": 1e30}));
    list.push(
        json!({"id": 901, "starts_at": NOW / 1000 + 60, "km": "far", "climb_m": -3,
        "route": "", "world": "grid/32n", "kind": "\u{202e}x", "join": "?room=../../etc"}),
    );
    let mut p = of(list);
    assert_eq!(p.rides().len(), 201);
    assert_eq!(p.find(key(901)).unwrap().0.room, "ride-901");
    assert_eq!(p.card(key(901)).len(), 2, "{:?}", p.card(key(901)));
    assert_eq!(labels(&p, Page::PlannedRides)[0], CHOOSE_DAY);
    p.rooms = rooms(&[("ride-3", usize::MAX, false)]);
    p.sort();
    for page in [Page::PlannedRides, Page::PlannedDays] {
        for r in p.rows(page) {
            let l = p.look(page, &r);
            assert!(r.label.chars().count() <= 20 && !r.label.is_empty());
            assert!(
                l.second.chars().count() <= LIST_SECOND_CHARS,
                "{}",
                l.second
            );
        }
    }
    for r in p.rides() {
        let lines = p.card(r.key).join("\n");
        assert!(
            lines.lines().all(|l| l.chars().count() <= CARD_CHARS),
            "{lines}"
        );
        assert!(p.card_title(r.key).chars().count() <= TITLE_CHARS);
    }
    let s = p.sheet(None);
    assert!(
        s.next
            .iter()
            .all(|n| n.name.chars().count() <= WALL_NAME_CHARS)
    );
}

/// The calendar file made here, and what the card says of where it went.
#[test]
fn the_calendar_file() {
    let mut p = of(vec![ride(7, "Tuesday ride", 25)]);
    let (name, text) = p.own_file(key(7), "ride.invalid").unwrap();
    assert_eq!(name, "ocw-ride-7.ics");
    let flat = text.replace("\r\n ", "");
    for l in [
        "UID:ride-7@ride.invalid",
        "DTSTART:20261229T100000Z",
        "SUMMARY:Tuesday ride",
    ] {
        assert!(flat.lines().any(|x| x == l), "{l}\n{flat}");
    }
    assert!(flat.contains("Route: Vaduz – Malbun\\nLength: 13.3 km\\, 1148 m up"));
    assert!(
        p.rows(Page::PlannedRide(key(7)))[0].confirm
            == Some(Activate::Command(format!("{FILE_COMMAND} {}", key(7))))
    );
    let starts = NOW + 25 * HOUR;
    p.file_went(
        key(7),
        starts,
        Ok("~/a-very-long-folder-name/OCW/Calendar/ocw-ride-7.ics".into()),
    );
    let card = p.card(key(7));
    assert!(
        card.concat().contains("Calendar/ocw-ride-7.ics"),
        "{card:?}"
    );
    assert!(p.card_status(key(7)).starts_with("Saved."));
    let deep = format!("/{}/OCW/Calendar/ocw-ride-7.ics", "x".repeat(300));
    p.file_went(key(7), starts, Ok(deep));
    let long = p.card(key(7));
    assert_eq!(long.len(), 7);
    // Before the ride's facts: a small window leaves out the last ones.
    assert!(long[1].starts_with('…') && long[2].ends_with("ocw-ride-7.ics"));
    p.file_went(key(7), starts, Err("no space left".into()));
    assert!(p.card(key(7))[1].contains("no space left"));
    assert!(p.card_status(key(7)).starts_with("You can join"));
    p.forget_filed();
    assert_eq!(p.card(key(7)).len(), 5);
}

#[test]
fn where_the_server_has_them() {
    let list = |u| rides_url(u);
    let at = "https://ride.invalid/id/rides.json";
    assert_eq!(list("https://ride.invalid/join.json").as_deref(), Some(at));
    assert_eq!(
        list("https://ride.invalid/join.json?room=x/y").as_deref(),
        Some(at)
    );
    assert_eq!(list("nonsense"), None);
    assert_eq!(
        file_url("https://ride.invalid/join.json", "7").as_deref(),
        Some("https://ride.invalid/id/rides/7.ics")
    );
}

/// The list changes under the rider's hand: the first ride has the focus at
/// first (not *Choose a day*), it stays on its ride, and Back from a card
/// leads to its row.
#[test]
fn the_focus_stays_on_its_ride() {
    let mut m = Menu::default();
    let mut p = of((0..7).map(|i| ride(i, "Ride", 20 * i + 1)).collect());
    m.set_room_list(Some(crate::menu::room::RoomList::default()));
    m.apply(Action::OpenSub(Page::PlannedRides));
    m.refresh(&|q| p.rows(q));
    let focused = |m: &Menu| {
        let row = m.shown_rows()[m.focus()].expect("a row");
        m.all_rows()[row].confirm.clone()
    };
    let is = |i| Some(Activate::Open(Page::PlannedRide(key(i))));
    assert_eq!(focused(&m), is(0));
    m.apply_with(Action::Down, |q| p.rows(q));
    assert_eq!(focused(&m), is(1));
    let less: Vec<Value> = (1..4).map(|i| ride(i, "Ride", 20 * i + 1)).collect();
    p.update(parse(&Value::from(less).to_string()).unwrap());
    m.refresh(&|q| p.rows(q));
    assert_eq!(focused(&m), is(1));
    m.apply_with(Action::Confirm, |q| p.rows(q));
    assert_eq!(m.page(), Some(MenuPage::Sub(Page::PlannedRide(key(1)))));
    m.apply_with(Action::Back, |q| p.rows(q));
    assert_eq!(focused(&m), is(1));
    // From the days, a day and one of its rides back to *Choose a day*, not
    // to the ride opened before.
    let days = Some(Activate::Open(Page::PlannedDays));
    while focused(&m) != days {
        m.apply_with(Action::Down, |q| p.rows(q));
    }
    for _ in 0..3 {
        m.apply_with(Action::Confirm, |q| p.rows(q));
    }
    assert!(matches!(
        m.page(),
        Some(MenuPage::Sub(Page::PlannedRide(_)))
    ));
    for _ in 0..3 {
        m.apply_with(Action::Back, |q| p.rows(q));
    }
    assert_eq!(m.page(), Some(MenuPage::Sub(Page::PlannedRides)));
    assert_eq!(focused(&m), days);
    // A day of the calendar opens over the list, on its first ride.
    let day = i32::try_from(p.day_of(key(3)).unwrap()).unwrap();
    m.apply_with(Action::OpenSub(Page::PlannedDay(day)), |q| p.rows(q));
    assert_eq!(focused(&m), is(2));
    m.apply_with(Action::Back, |q| p.rows(q));
    assert_eq!(m.page(), Some(MenuPage::Sub(Page::PlannedRides)));
}

/// The open card's wait without an app (spec 3.2.8 stage 8): it joins once,
/// three seconds after the room opened, by whichever answer; a reason of the
/// server is cut and cleaned.
#[test]
fn the_open_card_waits() {
    let opens = NOW + 90_000;
    let said = |state: &str| {
        let a = json!({"room": "ride-7", "state": state, "now": NOW, "opens_at": opens,
            "starts_at": opens + 15 * 60_000, "waiting": 1,
            "reason": format!("\u{202e}no world\n{}", "x".repeat(300))});
        Reply::from_http(404, &a.to_string(), "ride-7")
    };
    let mut r = ride(7, "Tuesday ride", 0);
    r["starts_at"] = ((opens + 15 * 60_000) / 1000).into();
    for listed in [false, true] {
        let mut p = of(vec![r.clone()]);
        p.rooms = rooms(&[]);
        p.room_said(key(7), &said("planned"), false);
        assert!(p.big(key(7)).is_none(), "not open: beside the list");
        assert!(!p.watch(Some(key(7)), NOW, 0.0));
        assert!(p.big(key(7)).is_none(), "not told on this card yet");
        p.room_said(key(7), &said("planned"), false);
        assert!(!p.watch(Some(key(7)), NOW + 400, 0.4));
        assert_eq!(p.big(key(7)).unwrap(), "Opens in 1:30");
        assert_eq!(
            p.wait_text(key(7)),
            ["It joins by itself then.", "1 rider waiting"]
        );
        assert!(!p.watch(Some(key(7)), opens + 200, 90.2));
        assert_eq!(p.big(key(7)).unwrap(), "Opening …");
        assert_eq!(p.card_status(key(7)), "");
        if listed {
            p.set_rooms(rooms(&[("ride-7", 3, false)]));
        } else {
            p.room_said(key(7), &Reply::Open, false);
        }
        let first = |p: &Planned| labels(p, Page::PlannedRide(key(7)))[0].clone();
        assert!(!p.watch(Some(key(7)), opens + 1_000, 91.0));
        assert_eq!(
            (p.big(key(7)).unwrap(), first(&p)),
            ("Joining in 3 s".into(), DO_NOT_JOIN.into())
        );
        assert!(!p.watch(Some(key(7)), opens + 3_500, 93.5));
        assert_eq!(p.big(key(7)).unwrap(), "Joining in 1 s");
        assert!(p.watch(Some(key(7)), opens + 4_000, 94.0));
        assert_eq!(first(&p), DO_NOT_JOIN, "until it joins");
        assert!(p.join_now());
        assert_eq!(first(&p), open_rooms::JOIN);
        assert!(!p.watch(Some(key(7)), opens + 4_020, 94.1), "once");
        assert!(!p.join_now());
        // Closed again, by the list: its own old word does not hold it open.
        p.set_rooms(rooms(&[("ride-7", 3, false)]));
        p.set_rooms(rooms(&[]));
        assert!(!p.can_join(key(7)));
    }
    let mut p = of(vec![r]);
    p.room_said(key(7), &said("failed"), false);
    let says = p.card_status(key(7));
    assert!(
        says.starts_with("Its room could not be opened: no world"),
        "{says}"
    );
    assert!(
        says.chars().count() < 130 && !says.contains(['\n', '\u{202e}']),
        "{says}"
    );
}

fn subscribed(rides: Vec<Value>, id: i64) -> Planned {
    let mut p = of(rides);
    (p.can_subscribe, p.tells) = (true, true);
    p.subscribe(key(id), true).unwrap();
    p
}

/// What the ride's room says (`with`: more of the answer).
fn room_says(state: &str, with: Value) -> Reply {
    let mut v = json!({"room": "ride-7", "state": state});
    v.as_object_mut()
        .unwrap()
        .extend(with.as_object().unwrap().clone());
    Reply::from_http(404, &v.to_string(), "")
}

/// Subscribing: once, only a ride that is there, first in the list, kept and
/// read again; what cannot be read of a kept file is left out.
#[test]
fn a_subscription_is_kept_and_comes_first() {
    let list = vec![ride(7, "Tuesday ride", 25), ride(8, "Evening spin", 8)];
    let mut p = of(list.clone());
    let row = |p: &Planned| labels(p, Page::PlannedRide(key(7)))[0].clone();
    assert_eq!(row(&p), TO_CALENDAR, "an app that keeps none offers none");
    p.can_subscribe = true;
    assert_eq!(row(&p), SUBSCRIBE);
    assert_eq!(labels(&p, Page::PlannedRides)[0], "Evening spin");
    p.subscribe(key(7), true).unwrap();
    assert!(p.subscribe(key(7), true).is_err());
    assert!(p.subscribe(key(5), true).is_err());
    assert_eq!(row(&p), UNSUBSCRIBE);
    assert_eq!(
        labels(&p, Page::PlannedRides)[..2],
        ["Tuesday ride", "Evening spin"]
    );
    let sheet = p.sheet(None);
    assert_eq!(sheet.days.iter().filter(|d| d.mine).count(), 1);
    assert_eq!(
        sheet.next.iter().map(|n| n.mine).collect::<Vec<_>>(),
        [false, true],
        "the wall and the room's list go by the time"
    );
    assert_eq!(p.summary(), "next: today 18:00");
    // Kept, without the server's list.
    let mut kept = p.subscriptions();
    kept.as_array_mut().unwrap().extend([
        json!({"id": "x"}),
        json!(3),
        json!({"id": "9", "starts": i64::MAX, "room": "ride-9"}),
    ]);
    let mut q = empty();
    q.reset(true);
    q.set_subscriptions(&kept);
    assert_eq!(q.subscriptions(), p.subscriptions());
    assert_eq!(labels(&q, Page::PlannedRides)[0], "Tuesday ride");
    assert_eq!(q.day_of(key(7)), p.day_of(key(7)));
    q.update(parse(&Value::from(list).to_string()).unwrap());
    assert!(q.is_subscribed(key(7)));
    p.subscribe(key(7), false).unwrap();
    assert_eq!(p.subscriptions(), json!([]));
    assert!(p.subscribe(key(7), false).is_err());
    assert_eq!(subscribe_line("planned.subscribe 12 on"), Some((12, true)));
    assert_eq!(subscribe_line("planned.subscribe 12"), None);
    assert_eq!(subscribe_line("planned.wait on"), None);
}

/// The questions for a subscribed ride: none before the hour, then few, one
/// soon after the opening, none when it is over; never all apps at once.
#[test]
fn the_server_is_asked_rarely_for_a_subscribed_ride() {
    let mut p = subscribed(vec![ride(7, "Tuesday ride", 25)], 7);
    let opens = NOW + 25 * HOUR - 15 * 60_000;
    let ask = |p: &Planned, now: i64, j: f64| p.subscribed_ask(key(7), false, now, j).unwrap();
    assert!(ask(&p, NOW, 0.0) >= 23 * HOUR);
    assert_ne!(ask(&p, NOW, 0.0), ask(&p, NOW, 1.0));
    // From an hour before to a quarter of an hour after the opening.
    let (mut now, mut asked) = (opens - HOUR, Vec::new());
    for i in 0.. {
        now += ask(&p, now, f64::from(i % 5) / 4.0);
        if now > opens + 900_000 {
            break;
        }
        asked.push(now - opens);
    }
    let before = asked.iter().filter(|t| **t < 0).count();
    assert!((4..=8).contains(&before), "{asked:?}");
    let first = asked.iter().find(|t| **t >= 0).unwrap();
    assert!(*first <= 20_000, "{asked:?}");
    assert!(asked.len() < 35, "{asked:?}");
    // A kept time that cannot be is not believed.
    let mut q = p.clone();
    let mut kept = q.subscriptions();
    for opens in [i64::MIN, i64::MAX] {
        kept[0]["opens"] = opens.into();
        q.set_subscriptions(&kept);
        assert_eq!(ask(&q, NOW, 0.5), ask(&p, NOW, 0.5));
    }
    // Open: once a minute while the line stands, then every few minutes: the
    // ride may be moved.
    p.room_said(key(7), &Reply::Open, false);
    assert!(ask(&p, opens + 60_000, 0.0) >= 60_000);
    p.put_away(key(7));
    assert_eq!(ask(&p, opens + 60_000, 0.0), 300_000);
    // Moved by a few minutes the room stays open: no new opening, no new line.
    let on = Around {
        on: true,
        ..Around::default()
    };
    for (min, comes) in [(3, false), (90, true)] {
        let mut q = p.clone();
        q.now = opens + 5 * 60_000;
        let mut r = ride(7, "Tuesday ride", 25);
        r["starts_at"] = ((opens / 60_000 + 15 + min) * 60).into();
        q.update(parse(&Value::from(vec![r]).to_string()).unwrap());
        q.room_said(key(7), &Reply::Open, false);
        let line = q.follow_line(on, q.now, 0.0);
        assert_eq!(line.is_some(), comes, "by {min} min");
    }
    let start = opens + 15 * 60_000;
    let mut q = subscribed(vec![ride(7, "Tuesday ride", 25)], 7);
    assert_eq!(
        q.subscribed_ask(key(7), false, start + 601_000, 0.0),
        None,
        "too late to join"
    );
    q.room_said(key(7), &room_says("cancelled", json!({})), false);
    assert_eq!(q.subscribed_ask(key(7), false, opens, 0.0), None);
}

/// The line for its whole life by the server's words.
#[test]
fn the_line_of_an_open_room() {
    let start = NOW + HOUR;
    let mut p = subscribed(vec![ride(7, "Tuesday ride", 1)], 7);
    let on = Around {
        on: true,
        drawn: true,
        ..Around::default()
    };
    assert_eq!(p.follow_line(on, NOW, 0.0), None);
    p.room_said(key(7), &Reply::Open, false);
    let l = p.follow_line(on, start - 14 * 60_000, 1.0).unwrap();
    assert_eq!(
        (l.title.as_str(), l.says.as_str(), l.join, l.rings),
        (
            "Tuesday ride",
            "The room is open, it starts in 14 min.",
            true,
            true
        )
    );
    p.rang(key(7));
    assert!(!p.follow_line(on, start, 2.0).unwrap().rings);
    let l = p.follow_line(on, start + 5 * 60_000, 3.0).unwrap();
    assert_eq!(l.says, "The ride has started 5 min ago.");
    // Off, and on again: the same opening, without a second tone.
    assert_eq!(p.follow_line(Around::default(), start, 4.0), None);
    assert!(!p.follow_line(on, start, 5.0).unwrap().rings);
    assert_eq!(p.follow_line(on, start + 600_000, 6.0), None, "too late");
    // One answer that knows nothing is not its end; a few are.
    assert!(p.follow_line(on, start, 7.0).is_some());
    p.room_said(key(7), &room_says("unknown", json!({})), false);
    assert!(p.follow_line(on, start, 8.0).unwrap().join);
    for _ in 0..5 {
        p.room_said(key(7), &room_says("unknown", json!({})), false);
    }
    let l = p.follow_line(on, start, 9.0).unwrap();
    assert_eq!((l.says.as_str(), l.join), ("Its room is closed.", false));
    assert_eq!(p.follow_line(on, start, 9.0 + END_S), None);
    // Riding in its room, or its card open: none.
    for around in [
        Around {
            riding: Some("ride-7"),
            ..on
        },
        Around {
            card: Some(key(7)),
            ..on
        },
    ] {
        let mut p = subscribed(vec![ride(7, "Tuesday ride", 1)], 7);
        p.room_said(key(7), &Reply::Open, false);
        assert_eq!(p.follow_line(around, start, 1.0), None);
        assert_eq!(p.follow_line(on, start, 2.0), None, "nor after it");
        // Closed again and moved: the next opening has its line.
        let later = json!({"now": start, "opens_at": start + HOUR, "starts_at": start + 2 * HOUR});
        p.room_said(key(7), &room_says("planned", later), false);
        assert_eq!(p.follow_line(on, start, 3.0), None);
        p.room_said(key(7), &Reply::Open, false);
        assert!(p.follow_line(on, start + HOUR, 4.0).unwrap().rings);
    }
}
