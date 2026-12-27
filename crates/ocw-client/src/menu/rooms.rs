//! Riding with others at a picked place (spec 3.2.1 *Riding with others at
//! a place*), the same in both apps: a place picked in World → *Where to
//! ride* – on the globe, by the search, a featured, recent or near place –
//! joins a room of the app's server that is open right there, instead of
//! always leaving for a ride alone.
//!
//! [`fitting`] finds the room: open, not full, a free ride in the same
//! world (the earth, or the same grid zone) whose riders start within
//! [`FIT_KM`] of the place; of several the one with the most riders, then
//! the nearest. The pick's rows then offer [`WITH_OTHERS`] first (the
//! room's name, riders and distance) and [`ALONE`] second; without such a
//! room nothing changes. The rooms come from the server's join info
//! ([`crate::public::JoinInfo`]), fetched in the background
//! (`ocw_ui::rooms`): offline there are none.
//!
//! `room.join ID LAT LON` ([`JOIN_COMMAND`]) looks at the room again and
//! joins it; one that filled up or closed meanwhile is said in the rows
//! ([`NotJoined`]) beside the ride alone.

use ocw_worldstore::stream::grid::split_suffix;

use super::pages::{Activate, Row, short_label};
use super::places::{distance_km, distance_label};
use crate::public::{JoinInfo, MAIN_ROOM, RoomInfo};

/// How far from the picked place a room's start may be (km).
pub const FIT_KM: f64 = 5.0;
/// A rider of the room this near the picked place (km) rides there already.
pub const HERE_KM: f64 = 0.25;
/// What the row says then, instead of asking.
pub const RIDING_HERE: &str = "you ride here now";
/// The row that joins the room at the place.
pub const WITH_OTHERS: &str = "Ride here with others";
/// The row of the ride alone when there is a room, too.
pub const ALONE: &str = "Ride here alone";
/// `room.join ID LAT LON`: join the server's room, starting at the place.
pub const JOIN_COMMAND: &str = "room.join";
/// What the room `main` is called.
pub const MAIN_NAME: &str = "Public ride";

/// The server's rooms as the menu knows them now.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RoomsNow {
    /// The units of the distances.
    pub units: ocw_render::hud::Units,
    /// The server's join info (`None`: not asked yet, no server, offline).
    pub info: Option<JoinInfo>,
    /// The room of that server ridden in now.
    pub riding: Option<String>,
    /// Where the rider is now, latitude and longitude (`None`: not on the
    /// map).
    pub here: Option<(f64, f64)>,
    /// The join that did not work.
    pub failed: Option<NotJoined>,
}

/// A room that could not be joined from a picked place.
#[derive(Debug, Clone, PartialEq)]
pub struct NotJoined {
    pub lat: f64,
    pub lon: f64,
    /// "Sunday ride is full".
    pub why: String,
}

/// A room to ride in at a picked place.
#[derive(Debug, Clone, PartialEq)]
pub struct FittingRoom {
    pub id: String,
    pub name: String,
    /// The riders in it (`None`: an older server does not say).
    pub riders: Option<usize>,
    /// From the place to the room's start (km).
    pub distance_km: f64,
    /// The server starts the rider at the place itself; else (an older
    /// server) at the room's start.
    pub any_start: bool,
    /// The rider rides in it already.
    pub own: bool,
    /// ... and is at the place now ([`HERE_KM`]): nothing to change.
    pub riding_here: bool,
}

impl FittingRoom {
    /// What the room's row does: asks, then `line` - nothing for a rider
    /// who is there already ([`Self::value`] says so).
    pub fn confirm(&self, line: String) -> Activate {
        if self.riding_here {
            Activate::Disabled
        } else {
            Activate::Ask(line)
        }
    }

    /// "Sunday ride, 3 riders, 1.2 km" (the room's start from the place);
    /// an older server's room says that the ride starts there.
    pub fn value(&self, units: ocw_render::hud::Units) -> String {
        if self.riding_here {
            return RIDING_HERE.into();
        }
        let name = if self.own {
            "your ride".to_owned()
        } else {
            short_label(&self.name, 18)
        };
        let riders = match self.riders {
            None => String::new(),
            Some(0) => ", nobody yet".into(),
            Some(1) => ", 1 rider".into(),
            Some(n) => format!(", {n} riders"),
        };
        let km = distance_label(self.distance_km, units);
        if self.distance_km < 0.05 {
            format!("{name}{riders}, here")
        } else if self.any_start {
            format!("{name}{riders}, {km}")
        } else {
            format!("{name}{riders}, starts {km} away")
        }
    }
}

/// Whether `room` rides in the world a pick of `spec` opens: the earth
/// (its spec names a start) or the same grid zone – whichever version: the
/// join opens the room's.
fn same_world(room: &RoomInfo, spec: &str) -> bool {
    match split_suffix(spec) {
        (_, _, Some(_)) => room.earth,
        (_, Some(zone), None) => {
            !room.earth
                && room
                    .grid_zone()
                    .is_some_and(|z| z.eq_ignore_ascii_case(&zone))
        }
        _ => false,
    }
}

/// The room to ride in at (lat, lon), where a ride alone opens `spec`.
pub fn fitting(rooms: &RoomsNow, spec: &str, lat: f64, lon: f64) -> Option<FittingRoom> {
    all_fitting(rooms, spec, lat, lon).into_iter().next()
}

/// Every room that fits there, the one of [`fitting`] first.
pub fn all_fitting(rooms: &RoomsNow, spec: &str, lat: f64, lon: f64) -> Vec<FittingRoom> {
    let open = rooms.info.as_ref().map(JoinInfo::open_rooms);
    let mut out: Vec<FittingRoom> = open
        .unwrap_or_default()
        .into_iter()
        .filter_map(|r| {
            let own = rooms.riding.as_deref() == Some(r.id.as_str());
            let start = r.start.as_ref()?;
            let distance_km = distance_km((lat, lon), (start.lat, start.lon));
            let fits = r.state == "open"
                && r.route.is_none()
                && (!r.full || own)
                && distance_km <= FIT_KM
                && same_world(&r, spec);
            fits.then(|| FittingRoom {
                name: r.name(),
                riders: r.riders,
                distance_km,
                any_start: r.any_start,
                own,
                riding_here: own
                    && rooms
                        .here
                        .is_some_and(|h| self::distance_km((lat, lon), h) <= HERE_KM),
                id: r.id,
            })
        })
        .collect();
    out.sort_by(|a, b| {
        b.riders
            .unwrap_or(0)
            .cmp(&a.riders.unwrap_or(0))
            .then(a.distance_km.total_cmp(&b.distance_km))
            .then_with(|| a.id.cmp(&b.id))
    });
    out
}

/// `room.join ID LAT LON`.
pub fn join_line(room: &str, lat: f64, lon: f64) -> String {
    format!("{JOIN_COMMAND} {room} {lat:.6} {lon:.6}")
}

/// Likewise from the room's own start, without a place.
pub fn join_there(room: &str) -> String {
    format!("{JOIN_COMMAND} {room}")
}

/// The rows that ride from a picked place: with others (the fitting room,
/// `with` its line) and alone (`alone`), or `None` without a room and
/// without a join that just failed there.
pub fn ride_rows(
    rooms: &RoomsNow,
    spec: &str,
    (lat, lon): (f64, f64),
    title: &str,
    alone: String,
) -> Option<Vec<Row>> {
    let row = |label: &str, value: String, confirm: Activate| Row {
        label: label.into(),
        value: Some(value),
        left: None,
        right: None,
        confirm: Some(confirm),
    };
    let first = match fitting(rooms, spec, lat, lon) {
        Some(r) => row(
            WITH_OTHERS,
            r.value(rooms.units),
            r.confirm(join_line(&r.id, lat, lon)),
        ),
        None => {
            let f = rooms
                .failed
                .as_ref()
                .filter(|f| distance_km((lat, lon), (f.lat, f.lon)) < 0.05)?;
            row(WITH_OTHERS, short_label(&f.why, 40), Activate::Disabled)
        }
    };
    Some(vec![
        first,
        row(ALONE, short_label(title, 30), Activate::Ask(alone)),
    ])
}

/// The row of a picked place that rides there and takes the focus: *Ride
/// from here*, or *Ride here with others* – with only its reason in it (the
/// room filled up), *Ride here alone*.
pub fn focus_row(rows: &[Row]) -> Option<usize> {
    use super::streamed::RIDE_FROM_HERE;
    let rides = |r: &Row| !matches!(r.confirm, None | Some(Activate::Disabled));
    rows.iter().position(|r| {
        r.label == RIDE_FROM_HERE || r.label == ALONE || (r.label == WITH_OTHERS && rides(r))
    })
}

/// The join info of `room` read again right before joining: whether it
/// still takes a rider, else why not, in the words of the waiting card
/// (`status` and `body` the HTTP answer). What the server says there is
/// text from outside: the reason is one the app can show, with the room's
/// known `name` where the server's has nothing left.
pub fn still_open(
    room: &str,
    name: &str,
    own: bool,
    status: u16,
    body: &str,
) -> Result<JoinInfo, String> {
    use crate::room_wait::{Reply, card};
    use ocw_render::font::readable;
    let clean = |t: Option<String>| t.map(|t| readable(&t)).filter(|t| !t.is_empty());
    let mut reply = Reply::from_http(status, body, room);
    if let Reply::Room(a) = &mut reply {
        a.title = clean(a.title.take()).map(|t| short_label(&t, 40));
        a.reason = clean(a.reason.take());
        // (Without a title the card names the room's id.)
        if a.title.is_none()
            && a.state
                .is_some_and(|s| s != crate::room_wait::RoomState::Unknown)
        {
            a.title = Some(name.to_owned());
        }
    }
    match reply {
        Reply::Open => {
            let info = JoinInfo::parse(body).map_err(|e| format!("the server's answer: {e}"))?;
            if info.full && !own {
                return Err(format!("{name} is full"));
            }
            Ok(info)
        }
        // The planned ones say when they open, on a card; here: not open.
        Reply::Room(a) if matches!(a.state, Some(crate::room_wait::RoomState::Planned)) => {
            Err(format!("{name} is not open yet"))
        }
        Reply::Room(a) if a.title.is_none() => Err(format!("{name} is not open any more")),
        reply @ Reply::Room(_) => Err(card(&reply, 0, &|_| 0).heading),
        Reply::Unreachable(e) => Err(format!("the server did not answer ({e})")),
    }
}

/// Whether `room` is the server's own.
pub fn is_main(room: &str) -> bool {
    room.is_empty() || room == MAIN_ROOM
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menu::streamed::{
        PickPlace, RIDE_FROM_HERE, START_POINT, StartPick, alone_query, page_query_at, pick_rows,
        room_query,
    };
    use ocw_worldstore::world_list::StartAt;

    const EARTH: &str =
        "https://h.invalid/worlds/earth/versions/2026.12.21.3.json#47.141000,9.521000";
    const GRID: &str = "https://h.invalid/worlds/grid/v1/root.json#32N";
    const HERE: (f64, f64) = (47.1410, 9.5210);

    /// A room `km` north of [`HERE`] on the earth.
    fn room(id: &str, km: f64, riders: usize) -> serde_json::Value {
        serde_json::json!({
            "id": id, "title": format!("{id} of Ada"), "state": "open", "riders": riders,
            "earth_version": "2026.12.21.3", "any_start": true,
            "start": {"lat": HERE.0 + km / 111.195, "lon": HERE.1, "name": "Vaduz"},
        })
    }

    fn info(rooms: Vec<serde_json::Value>) -> JoinInfo {
        let json = serde_json::json!({
            "webtransport": "https://203.0.113.7:47801",
            "cert_hashes": ["ab".repeat(32)],
            "rooms": rooms,
        });
        JoinInfo::parse(&json.to_string()).unwrap()
    }

    fn now(rooms: Vec<serde_json::Value>) -> RoomsNow {
        RoomsNow {
            info: Some(info(rooms)),
            ..Default::default()
        }
    }

    fn with(mut r: serde_json::Value, k: &str, v: serde_json::Value) -> serde_json::Value {
        r[k] = v;
        r
    }

    fn id_of(rooms: Vec<serde_json::Value>, spec: &str) -> Option<String> {
        fitting(&now(rooms), spec, HERE.0, HERE.1).map(|r| r.id)
    }

    /// Open, not full, a free ride, the same world, within 5 km – and only
    /// then.
    #[test]
    fn a_room_fits_only_when_a_rider_can_join_it_there() {
        let ok = || room("tuesday", 1.2, 3);
        assert_eq!(id_of(vec![ok()], EARTH).as_deref(), Some("tuesday"));
        // Just inside and just outside 5 km.
        assert!(id_of(vec![room("in", 4.99, 1)], EARTH).is_some());
        assert_eq!(id_of(vec![room("out", 5.01, 9)], EARTH), None);
        assert_eq!(id_of(vec![with(ok(), "full", true.into())], EARTH), None);
        assert_eq!(
            id_of(vec![with(ok(), "state", "loading".into())], EARTH),
            None
        );
        assert_eq!(
            id_of(vec![with(ok(), "route", "Malbun".into())], EARTH),
            None
        );
        // An older server's room without a start place.
        assert_eq!(
            id_of(vec![with(ok(), "start", serde_json::Value::Null)], EARTH),
            None
        );
        // Another world: a grid's room for a pick on the earth and the
        // other way round, another zone.
        assert_eq!(id_of(vec![ok()], GRID), None);
        let grid = |zone: &str| {
            serde_json::json!({
                "id": "g", "title": "g", "state": "open", "riders": 1, "world": zone,
                "world_grid_version": "v2", "start": {"lat": HERE.0, "lon": HERE.1},
            })
        };
        assert!(id_of(vec![grid("grid/32n")], GRID).is_some());
        assert_eq!(id_of(vec![grid("grid/31n")], GRID), None);
        assert_eq!(id_of(vec![grid("grid/32n")], EARTH), None);
        // A package's pick (no room of a package fits).
        assert_eq!(id_of(vec![ok()], "https://h.invalid/x/manifest.json"), None);
    }

    /// Several: the most riders first, then the nearest.
    #[test]
    fn the_fullest_room_then_the_nearest() {
        let rooms = vec![
            room("near", 0.5, 2),
            room("far", 4.0, 5),
            room("mid", 2.0, 5),
        ];
        assert_eq!(id_of(rooms, EARTH).as_deref(), Some("mid"));
    }

    /// The rider's own room at the place they ride at: said, not asked; a
    /// kilometre on it moves them back, and in another room it asks.
    #[test]
    fn the_place_ridden_at_now_is_said_not_asked() {
        let mut n = now(vec![room("tuesday", 0.0, 3)]);
        n.riding = Some("tuesday".into());
        let with = |n: &RoomsNow| {
            let rows = pick_rows(&pick(), n);
            let i = rows.iter().position(|r| r.label == WITH_OTHERS).unwrap();
            (
                rows[i].clone(),
                focus_row(&rows).map(|f| rows[f].label.clone()),
            )
        };
        n.here = Some((HERE.0 + 0.001, HERE.1));
        let (row, focus) = with(&n);
        assert_eq!(row.value.as_deref(), Some(RIDING_HERE));
        assert_eq!(row.confirm, Some(Activate::Disabled));
        assert_eq!(focus.as_deref(), Some(ALONE));
        for (here, riding) in [
            (Some((HERE.0 + 0.01, HERE.1)), "tuesday"),
            (None, "tuesday"),
            (Some(HERE), "other"),
        ] {
            n.here = here;
            n.riding = Some(riding.into());
            let (row, focus) = with(&n);
            assert!(matches!(row.confirm, Some(Activate::Ask(_))), "{row:?}");
            assert_eq!(focus.as_deref(), Some(WITH_OTHERS));
        }
    }

    /// The server's own room counts, too (the join info's top level).
    #[test]
    fn the_server_s_own_room_fits() {
        let json = serde_json::json!({
            "webtransport": "https://203.0.113.7:47801",
            "cert_hashes": ["ab".repeat(32)],
            "earth_version": "2026.12.21.3", "riders": 4, "any_start": true,
            "start": {"lat": HERE.0, "lon": HERE.1},
        });
        let n = RoomsNow {
            info: Some(JoinInfo::parse(&json.to_string()).unwrap()),
            ..Default::default()
        };
        let r = fitting(&n, EARTH, HERE.0, HERE.1).unwrap();
        assert!(is_main(&r.id));
        assert_eq!(
            r.value(ocw_render::hud::Units::Metric),
            "Public ride, 4 riders, here"
        );
        // Full, or on a route: not.
        for (k, v) in [("full", true.into()), ("route", "Malbun".into())] {
            let mut j = json.clone();
            j[k] = v;
            let n = RoomsNow {
                info: Some(JoinInfo::parse(&j.to_string()).unwrap()),
                ..Default::default()
            };
            assert_eq!(fitting(&n, EARTH, HERE.0, HERE.1), None, "{k}");
        }
    }

    fn pick() -> StartPick {
        StartPick {
            lat: HERE.0,
            lon: HERE.1,
            place: PickPlace::Built {
                spec: EARTH.into(),
                title: "Liechtenstein".into(),
                start: None,
                road: None,
            },
        }
    }

    /// From the menu row to the browser's page: with others first, alone
    /// second (today's ride), and without a room today's rows.
    #[test]
    fn the_pick_offers_the_room_first_and_the_ride_alone_second() {
        let alone = format!("world.open \"{EARTH}\"");
        let rows = pick_rows(&pick(), &now(vec![room("tuesday", 1.2, 3)]));
        let labels: Vec<&str> = rows.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(labels, [START_POINT, WITH_OTHERS, ALONE]);
        assert_eq!(
            rows[1].value.as_deref(),
            Some("tuesday of Ada, 3 riders, 1.2 km")
        );
        assert_eq!(
            rows[1].confirm,
            Some(Activate::Ask("room.join tuesday 47.141000 9.521000".into()))
        );
        assert_eq!(rows[2].confirm, Some(Activate::Ask(alone.clone())));
        // Offline, no server, no room near: as ever.
        for n in [
            RoomsNow::default(),
            now(vec![]),
            now(vec![room("out", 5.01, 9)]),
        ] {
            let rows = pick_rows(&pick(), &n);
            assert_eq!(rows.len(), 2);
            assert_eq!(rows[1].label, RIDE_FROM_HERE);
            assert_eq!(rows[1].confirm, Some(Activate::Ask(alone.clone())));
        }
        // An older server starts everyone at the room's start: said.
        let old = with(room("tuesday", 3.2, 1), "any_start", false.into());
        let rows = pick_rows(&pick(), &now(vec![old]));
        assert_eq!(
            rows[1].value.as_deref(),
            Some("tuesday of Ada, 1 rider, starts 3.2 km away")
        );
        // The browser's page of the room: the page's own options kept, the
        // ride alone beside it for a room that closes on the way.
        let q = room_query(
            "?name=Ada&world=old&near=1,2&server=x&at=3,4",
            "tuesday",
            HERE,
            Some((GRID, Some(StartAt::Local([1500.0, -20.0])))),
        );
        assert_eq!(
            q,
            "?name=Ada&together=1&room=tuesday&pick=47.141000,9.521000&alone=world%3Dhttps%253A%252F%252Fh.invalid%252Fworlds%252Fgrid%252Fv1%252Froot.json%252332N%26free%3D1%26near%3D1500%2C-20"
        );
        // Its ride alone is the pick's own.
        assert_eq!(
            alone_query(&q),
            Some(page_query_at(
                "?name=Ada",
                GRID,
                Some(StartAt::Local([1500.0, -20.0]))
            ))
        );
        assert_eq!(alone_query("?together=1&room=tuesday"), None);
        // Nothing but a ride comes out of it.
        assert_eq!(
            alone_query("?name=Ada&alone=world%3Dx%26server%3Dy%26free%3D1").as_deref(),
            Some("?name=Ada&world=x&free=1")
        );
        assert!(room_query("", "main", HERE, None).starts_with("?together=1&pick="));
        // A later pick alone leaves all of it behind.
        let q = page_query_at(&q, GRID, Some(StartAt::LatLon(1.0, 2.0)));
        assert!(q.starts_with("?name=Ada&world="), "{q}");
        assert!(!q.contains("pick=") && !q.contains("alone=") && !q.contains("room="));
    }

    /// The room filled up or closed between the list and the join: the
    /// rows say so and offer the ride alone.
    #[test]
    fn a_room_that_went_away_is_said_beside_the_ride_alone() {
        let body = |full: bool| {
            serde_json::json!({
                "webtransport": "https://203.0.113.7:47801",
                "cert_hashes": ["ab".repeat(32)], "room": "tuesday", "full": full,
            })
            .to_string()
        };
        assert!(still_open("tuesday", "Tuesday", false, 200, &body(false)).is_ok());
        assert_eq!(
            still_open("tuesday", "Tuesday", false, 200, &body(true)).unwrap_err(),
            "Tuesday is full"
        );
        // Full with the rider in it.
        assert!(still_open("tuesday", "Tuesday", true, 200, &body(true)).is_ok());
        for (status, text, why) in [
            (404, "no such room", "Tuesday is not open any more"),
            (
                404,
                r#"{"room":"tuesday","state":"unknown","now":1}"#,
                "Tuesday is not open any more",
            ),
            (
                404,
                r#"{"room":"tuesday","state":"ended","title":"Bea's ride"}"#,
                "Bea's ride has ended",
            ),
            (503, "", "the server did not answer (HTTP 503)"),
        ] {
            let e = still_open("tuesday", "Tuesday", false, status, text).unwrap_err();
            assert_eq!(e, why);
            let mut n = now(vec![]);
            n.failed = Some(NotJoined {
                lat: HERE.0,
                lon: HERE.1,
                why: e,
            });
            let rows = pick_rows(&pick(), &n);
            assert_eq!(rows[1].confirm, Some(Activate::Disabled));
            assert!(rows[1].value.is_some());
            assert_eq!(rows[2].label, ALONE);
            assert!(
                matches!(&rows[2].confirm, Some(Activate::Ask(l)) if l.starts_with("world.open"))
            );
        }
    }

    /// The words of a room that went away are the server's: what the app
    /// cannot show is left out, and the known name stands in for nothing.
    #[test]
    fn a_closed_rooms_title_is_one_the_app_can_show() {
        let said = |v: serde_json::Value| {
            let e = still_open("tuesday", "Tuesday", false, 404, &v.to_string()).unwrap_err();
            assert!(ocw_render::font::covers(&e), "{e:?}");
            assert!(e.chars().count() <= 300, "{e:?}");
            e
        };
        let odd = "\u{202e}東京 Z\u{335}\u{321}a\u{300}lgo";
        for (state, end) in [("ended", "has ended"), ("cancelled", "was cancelled")] {
            for (title, name) in [(odd, "Zalgo"), ("\u{202e}東京", "Tuesday")] {
                let e = said(serde_json::json!({"state": state, "title": title}));
                assert_eq!(e, format!("{name} {end}"));
            }
        }
        let e = said(
            serde_json::json!({"state": "failed", "title": "W".repeat(5000),
            "reason": format!("no map {odd}")}),
        );
        assert!(e.ends_with("did not open: no map Zalgo"), "{e}");
        said(serde_json::json!({"state": "unknown", "title": odd}));
    }

    /// The room ridden now stays the choice when it is the fitting one –
    /// also full – and says so.
    #[test]
    fn the_rider_s_own_room_is_theirs() {
        let mut n = now(vec![with(room("tuesday", 1.2, 8), "full", true.into())]);
        n.riding = Some("tuesday".into());
        let r = fitting(&n, EARTH, HERE.0, HERE.1).unwrap();
        assert!(r.own);
        assert_eq!(
            r.value(ocw_render::hud::Units::Metric),
            "your ride, 8 riders, 1.2 km"
        );
    }
}
