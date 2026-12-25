//! World → Change world's streamed worlds (spec 3.2.1 *World menu*, 4.7.4),
//! the same in both apps: the worlds the server offers
//! ([`ocw_worldstore::world_list`]), one row per region with its area,
//! size and whether it is cached here, each selectable (after "Change the
//! ride?"); while the list loads a row says so, and when the server does
//! not answer a row offers a retry – the worlds already cached stay
//! listed by the app beside it, the menu never waits.
//!
//! The rows' lines are console commands both apps have:
//! [`OPEN_COMMAND`] (`world.open SPEC [--start X,Z | --at LAT,LON]`: the desktop switches
//! the ride, the browser opens the page of that world – alone in both: a
//! rider in a shared ride leaves it) and [`REFRESH_COMMAND`] (fetch the list
//! again).
//!
//! **A start point on the globe** (spec 3.2.1 *Start point on the
//! globe*): the globe beside the page marks the listed worlds' built
//! areas; a point picked on it becomes a [`StartPick`] – inside a built
//! area its place in that world's metres (and the road it snaps to when
//! the app knows the roads there), else "Not built yet" – shown as the
//! first rows of the list ([`pick_rows`]) with *Ride from here*:
//! `world.open SPEC --start X,Z` (`--at LAT,LON` for a package, whose
//! metres are only known once it is open), a free ride from the road
//! nearest that point, heading the way the road allows. A pick never
//! starts anywhere else: with no road near, the row says so.

use ocw_worldstore::world_list::{ListedWorld, NO_ROAD_NEAR, StartAt, locate};

use super::pages::{Activate, Row, info_row, short_label};
use super::rooms::{RoomsNow, ride_rows};

/// `world.open SPEC`: ride the streamed world `SPEC` (a free ride).
pub const OPEN_COMMAND: &str = "world.open";
/// `world.list-refresh`: fetch the server's world list again.
pub const REFRESH_COMMAND: &str = "world.list-refresh";
/// The row when the server's list could not be fetched.
pub const UNREACHABLE: &str = "Could not reach the world list - retry";
/// The row when the map server does not answer and the last list is shown.
pub const STALE: &str = "Map server not reached - retry";
/// The label of the loading / empty rows.
pub const STREAMED: &str = "Streamed worlds";

/// Where the server's list is.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum ListState {
    /// Not asked for yet (the Change world page asks when it opens).
    #[default]
    Idle,
    Loading,
    Loaded(Vec<ListedWorld>),
    /// Why it could not be fetched.
    Failed(String),
}

/// The row of a start point inside a built world.
pub const START_POINT: &str = "Start point";
/// The row that rides from the picked point.
pub const RIDE_FROM_HERE: &str = "Ride from here";
/// The row of a point outside every built world.
pub const NOT_BUILT: &str = "Not built yet";

/// The road a picked point snaps to, when the app has the roads there
/// (the world ridden now).
#[derive(Debug, Clone, PartialEq)]
pub struct RoadNear {
    /// Its name (`None`: an unnamed road).
    pub name: Option<String>,
    /// From the picked point to the road (m).
    pub distance_m: f64,
    /// Where on the road the ride starts.
    pub lat: f64,
    pub lon: f64,
}

/// Where a picked point is.
#[derive(Debug, Clone, PartialEq)]
pub enum PickPlace {
    /// In a listed world: what to open and where to start there
    /// ([`ListedWorld::spec_at`]; no start: the spec names it), its title
    /// and the road it snaps to, if known.
    Built {
        spec: String,
        title: String,
        start: Option<StartAt>,
        road: Option<RoadNear>,
    },
    /// In a listed world (its title), but its roads are known there and
    /// none is near.
    NoRoad { title: String },
    /// Outside every listed world's built area.
    NotBuilt,
    /// The server's list is not there (loading, offline): cannot tell.
    Unknown,
}

/// A point picked on the globe of Change world.
#[derive(Debug, Clone, PartialEq)]
pub struct StartPick {
    pub lat: f64,
    pub lon: f64,
    pub place: PickPlace,
}

impl StartPick {
    /// The pick at (lat, lon) among `worlds` (`listed`: whether the
    /// server's list is there; without it nothing can be told).
    pub fn at(worlds: &[ListedWorld], listed: bool, lat: f64, lon: f64) -> Self {
        let place = match locate(worlds, lat, lon) {
            Some((i, xz)) => {
                let (spec, start) = worlds[i].spec_at(lat, lon, xz);
                PickPlace::Built {
                    spec,
                    title: worlds[i].title.clone(),
                    start,
                    road: None,
                }
            }
            None if listed => PickPlace::NotBuilt,
            None => PickPlace::Unknown,
        };
        Self { lat, lon, place }
    }

    /// Whether a ride can start here.
    pub fn rideable(&self) -> bool {
        matches!(self.place, PickPlace::Built { .. })
    }

    /// The line *Ride from here* runs.
    pub fn ride_line(&self) -> Option<String> {
        match &self.place {
            PickPlace::Built { spec, start, .. } => Some(open_line_at(spec, *start)),
            _ => None,
        }
    }

    /// What the globe's bar says about it.
    pub fn bar_text(&self, units: ocw_render::hud::Units) -> String {
        let at = lat_lon_label(self.lat, self.lon);
        match &self.place {
            PickPlace::Built {
                title,
                road: Some(r),
                ..
            } => format!(
                "{title}: start on {} ({}) - Ride from here",
                road_label(r, units),
                at
            ),
            PickPlace::Built { title, .. } => {
                format!("{title}: start on the road nearest {at} - Ride from here")
            }
            PickPlace::NoRoad { title } => format!("{title}: {NO_ROAD_NEAR} ({at})"),
            PickPlace::NotBuilt => format!("Not built yet ({at})"),
            PickPlace::Unknown => format!("{at}: the world list is not loaded"),
        }
    }
}

/// "48.8123 N, 8.2041 E".
pub fn lat_lon_label(lat: f64, lon: f64) -> String {
    format!(
        "{:.4} {}, {:.4} {}",
        lat.abs(),
        if lat < 0.0 { 'S' } else { 'N' },
        lon.abs(),
        if lon < 0.0 { 'W' } else { 'E' }
    )
}

/// "Hauptstrasse, 40 m off" ("a road" when it has no name).
pub fn road_label(r: &RoadNear, units: ocw_render::hud::Units) -> String {
    let name = r.name.as_deref().unwrap_or("an unnamed road");
    if r.distance_m < 5.0 {
        name.to_owned()
    } else {
        format!("{name}, {} off", units.near_text(r.distance_m))
    }
}

/// The line that rides `spec` from the road nearest `start` (without one:
/// where the spec says, else a random road): `world.open "SPEC" --start
/// X,Z` or `--at LAT,LON`.
pub fn open_line_at(spec: &str, start: Option<StartAt>) -> String {
    match start {
        Some(StartAt::Local([x, z])) => {
            format!("{OPEN_COMMAND} \"{spec}\" --start {x:.0},{z:.0}")
        }
        Some(StartAt::LatLon(lat, lon)) => {
            format!("{OPEN_COMMAND} \"{spec}\" --at {lat:.6},{lon:.6}")
        }
        None => format!("{OPEN_COMMAND} \"{spec}\""),
    }
}

/// The rows of a picked point, above the list: where it is and *Ride
/// from here* (inside a built world) – or, with a room of the server open
/// there, *Ride here with others* and *Ride here alone*
/// ([`super::rooms`]) –, or *Not built yet* (no ride).
pub fn pick_rows(p: &StartPick, rooms: &RoomsNow) -> Vec<Row> {
    let at = lat_lon_label(p.lat, p.lon);
    match &p.place {
        PickPlace::Built {
            spec,
            title,
            start,
            road,
        } => {
            let mut rows = vec![info_row(
                START_POINT,
                Some(match road {
                    Some(r) => short_label(&road_label(r, rooms.units), 30),
                    None => at,
                }),
            )];
            let alone = open_line_at(spec, *start);
            match ride_rows(rooms, spec, (p.lat, p.lon), title, alone.clone()) {
                Some(two) => rows.extend(two),
                None => rows.push(Row {
                    label: RIDE_FROM_HERE.into(),
                    value: Some(short_label(title, 30)),
                    left: None,
                    right: None,
                    confirm: Some(Activate::Ask(alone)),
                }),
            }
            rows
        }
        PickPlace::NoRoad { .. } => vec![
            info_row(START_POINT, Some(at)),
            Row {
                label: RIDE_FROM_HERE.into(),
                value: Some("no road within 3 km".into()),
                left: None,
                right: None,
                confirm: Some(Activate::Disabled),
            },
        ],
        PickPlace::NotBuilt => vec![info_row(NOT_BUILT, Some(at))],
        PickPlace::Unknown => vec![info_row(START_POINT, Some("world list not loaded".into()))],
    }
}

/// What the rows show (with the app's cached worlds and the world ridden
/// now filled in).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StreamedWorlds {
    /// The units of the distances.
    pub units: ocw_render::hud::Units,
    /// The site asked ("ocw-files.newk.it").
    pub host: String,
    pub state: ListState,
    /// Worlds cached here, by [`ListedWorld::key`] or spec.
    pub cached: Vec<String>,
    /// The spec of the world ridden now.
    pub riding: Option<String>,
    /// The point picked on the globe, if any (its rows come first).
    pub pick: Option<StartPick>,
    /// The server's rooms: a pick near one offers it ([`super::rooms`]).
    pub rooms: RoomsNow,
    /// The last list that was loaded – this run's or the one kept on this
    /// device (the globe still draws those worlds offline).
    pub last: Vec<ListedWorld>,
    /// Bumped when the listed worlds change (the globe and the places
    /// follow).
    pub revision: u64,
    /// The last ask did not get through, so what is shown is the last
    /// list: when that was fetched ("21 Dec 2026, 14:05 UTC", if known).
    pub stale: Option<String>,
}

impl StreamedWorlds {
    /// The listed worlds (none while loading or after a failure).
    pub fn worlds(&self) -> &[ListedWorld] {
        match &self.state {
            ListState::Loaded(w) => w,
            _ => &[],
        }
    }

    /// The worlds the globe draws and picks in: the list, or the last
    /// one loaded while the list is not there.
    pub fn globe_worlds(&self) -> &[ListedWorld] {
        match &self.state {
            ListState::Loaded(w) => w,
            _ => &self.last,
        }
    }

    /// Whether `w` is cached here.
    pub fn is_cached(&self, w: &ListedWorld) -> bool {
        self.cached.iter().any(|c| *c == w.key() || *c == w.spec)
    }

    /// Whether `w` is ridden now.
    pub fn is_riding(&self, w: &ListedWorld) -> bool {
        self.riding
            .as_deref()
            .is_some_and(|r| same_spec(r, &w.spec))
    }

    /// Whether a world of this computer's list (its spec) is one of the
    /// server's (the app lists it once, as the server's).
    pub fn lists(&self, spec: &str) -> bool {
        self.worlds().iter().any(|w| same_spec(spec, &w.spec))
    }
}

/// Two specs of the same world: equal, wherever the ride starts there (an
/// earth's spec names its start, `#LAT,LON`).
fn same_spec(a: &str, b: &str) -> bool {
    let strip = |s: &str| {
        let s = s.trim().trim_matches('"');
        match ocw_worldstore::stream::grid::split_suffix(s) {
            (file, _, Some(_)) => file.to_string(),
            _ => s.to_string(),
        }
    };
    let (a, b) = (strip(a), strip(b));
    a == b
}

/// The line a world's row runs: `world.open "SPEC"`.
pub fn open_line(w: &ListedWorld) -> String {
    format!("{OPEN_COMMAND} \"{}\"", w.spec)
}

/// The browser's page of a streamed world (`world.open` there: another
/// world is another page): the page's query without its world, route,
/// start and session options, with `world=SPEC&free=1`.
pub fn page_query(query: &str, spec: &str) -> String {
    page_query_at(query, spec, None)
}

/// [`page_query`] starting near `start` (`near=X,Z` in the world's
/// metres, `at=LAT,LON`: the road nearest it). Another world is another
/// ride: a server, its room and a join link (which would take the page
/// back to that ride and its place) are left behind.
pub fn page_query_at(query: &str, spec: &str, start: Option<StartAt>) -> String {
    let mut parts = own_options(query);
    parts.push(format!("world={}", encode(spec)));
    parts.push("free=1".into());
    match start {
        Some(StartAt::Local([x, z])) => parts.push(format!("near={x:.0},{z:.0}")),
        Some(StartAt::LatLon(lat, lon)) => parts.push(format!("at={lat:.6},{lon:.6}")),
        None => {}
    }
    format!("?{}", parts.join("&"))
}

/// The page's options that are not of the ride it shows.
fn own_options(query: &str) -> Vec<String> {
    const DROP: [&str; 18] = [
        "world",
        "route",
        "route-from-server",
        "join",
        "room",
        "at",
        "open",
        "return",
        "free",
        "near",
        "start",
        "server",
        "cert-hash",
        "together",
        "pick",
        "alone",
        "farview",
        "lean",
    ];
    query
        .trim_start_matches('?')
        .split('&')
        .filter(|kv| !kv.is_empty())
        .filter(|kv| !DROP.contains(&kv.split('=').next().unwrap_or_default()))
        .map(str::to_owned)
        .collect()
}

/// The browser's page that joins `room` of the server at a picked place
/// (`together=1&room=ID&pick=LAT,LON`): the page fetches the room's join
/// info and opens its world, the hello names the place. `alone`: the ride
/// alone there (what `world.open` would open), for the page's *Ride here
/// alone* when the room is gone or full by then ([`alone_query`]).
pub fn room_query(
    query: &str,
    room: &str,
    (lat, lon): (f64, f64),
    alone: Option<(&str, Option<StartAt>)>,
) -> String {
    let mut parts = own_options(query);
    parts.push("together=1".into());
    if !super::rooms::is_main(room) {
        parts.push(format!("room={}", encode(room)));
    }
    parts.push(format!("pick={lat:.6},{lon:.6}"));
    if let Some((spec, start)) = alone {
        let ride = page_query_at("", spec, start);
        parts.push(format!("alone={}", encode(ride.trim_start_matches('?'))));
    }
    format!("?{}", parts.join("&"))
}

/// The ride alone of a [`room_query`] page (`None`: not one; index.html's
/// `aloneQuery`, the same rule).
pub fn alone_query(query: &str) -> Option<String> {
    let alone = query
        .trim_start_matches('?')
        .split('&')
        .find_map(|kv| kv.strip_prefix("alone="))
        .and_then(decode)?;
    let ride: Vec<&str> = alone
        .split('&')
        .filter(|kv| matches!(kv.split('=').next(), Some("world" | "free" | "near" | "at")))
        .collect();
    if !ride.iter().any(|kv| kv.starts_with("world=")) {
        return None;
    }
    let mut parts = own_options(query);
    parts.extend(ride.into_iter().map(str::to_owned));
    Some(format!("?{}", parts.join("&")))
}

/// `decodeURIComponent` (`None`: not valid).
fn decode(s: &str) -> Option<String> {
    let mut out = Vec::with_capacity(s.len());
    let mut it = s.bytes();
    while let Some(b) = it.next() {
        if b != b'%' {
            out.push(b);
            continue;
        }
        let hex = [it.next()?, it.next()?];
        out.push(u8::from_str_radix(std::str::from_utf8(&hex).ok()?, 16).ok()?);
    }
    String::from_utf8(out).ok()
}

/// `encodeURIComponent`.
fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// "11000 km2, 2.0 GB, cached - riding".
pub fn value(s: &StreamedWorlds, w: &ListedWorld) -> String {
    let mut v = w.summary();
    if s.is_cached(w) {
        if !v.is_empty() {
            v.push_str(", ");
        }
        v.push_str("cached");
    }
    if v.is_empty() {
        v.push_str("streamed");
    }
    if s.is_riding(w) {
        v.push_str(" - riding");
    }
    v
}

/// The rows: a picked point's first ([`pick_rows`]), then one per world,
/// or the state of the list.
pub fn rows(s: &StreamedWorlds) -> Vec<Row> {
    let mut out = s
        .pick
        .as_ref()
        .map(|p| pick_rows(p, &s.rooms))
        .unwrap_or_default();
    out.extend(list_rows(s));
    out
}

/// The list's rows (one per world, or its state), without a pick's:
/// *Where to ride* puts those first, above the places (spec 4.7.5 E6).
pub fn list_rows(s: &StreamedWorlds) -> Vec<Row> {
    let host = short_label(&s.host, 24);
    match &s.state {
        // Not asked for (an app without a list, the frame before the
        // page asks).
        ListState::Idle => Vec::new(),
        ListState::Loading => {
            vec![info_row(STREAMED, Some(format!("loading from {host} ...")))]
        }
        ListState::Failed(_) => vec![Row {
            label: UNREACHABLE.into(),
            value: Some(host),
            left: None,
            right: None,
            confirm: Some(Activate::Command(REFRESH_COMMAND.into())),
        }],
        ListState::Loaded(list) if list.is_empty() => {
            vec![info_row(STREAMED, Some(format!("none on {host}")))]
        }
        ListState::Loaded(list) => list
            .iter()
            .map(|w| Row {
                label: short_label(&w.title, 34),
                value: Some(value(s, w)),
                left: None,
                right: None,
                confirm: Some(Activate::Ask(open_line(w))),
            })
            .collect(),
    }
}

/// Where to ride's one row of the list since 4.7.5 E6 part 2 (one
/// world: the listed worlds are not rows any more, only what places and
/// picks are located in): the retry row when the list did not come, or
/// since when what the globe shows is not fresh.
pub fn status_rows(s: &StreamedWorlds) -> Vec<Row> {
    let retry = |label: &str, value: String| {
        vec![Row {
            label: label.into(),
            value: Some(value),
            left: None,
            right: None,
            confirm: Some(Activate::Command(REFRESH_COMMAND.into())),
        }]
    };
    match (&s.state, &s.stale) {
        (ListState::Loaded(_) | ListState::Failed(_), Some(at)) => {
            retry(STALE, format!("last list: {at}"))
        }
        (ListState::Failed(_), None) => list_rows(s),
        _ => Vec::new(),
    }
}

/// The page's note about the list ("From ocw-files.newk.it: …").
pub fn note(s: &StreamedWorlds) -> String {
    match &s.state {
        ListState::Failed(why) => format!(
            "The world list of {} did not answer ({}). Worlds cached here are still listed.",
            s.host,
            short_label(why, 60)
        ),
        _ => format!(
            "Streamed worlds of {}: Confirm rides one (streamed as you ride, cached for later), or pick a point on the globe to ride from there.",
            s.host
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_worldstore::world_list::{Answer, ListFetch, ListedArea, ListedKind};

    fn grid(title: &str, zone: &str) -> ListedWorld {
        ListedWorld {
            title: title.into(),
            kind: ListedKind::Grid {
                version: "v1".into(),
                zone: zone.into(),
            },
            spec: format!("https://h.invalid/worlds/grid/v1/root.json#{zone}"),
            bytes: 2_000_000_000,
            area_km2: Some(10752.0),
            routes: Vec::new(),
            area: None,
            names: Vec::new(),
        }
    }

    /// Loading, failed (the retry row runs the refresh), empty, loaded
    /// (each world a row asking before it opens the world), cached and
    /// riding marks; never a "No world package found" row.
    #[test]
    fn the_rows_follow_the_list() {
        let mut s = StreamedWorlds {
            host: "files.invalid".into(),
            ..Default::default()
        };
        assert!(rows(&s).is_empty());
        s.state = ListState::Loading;
        let r = rows(&s);
        assert_eq!(r.len(), 1);
        assert!(r[0].value.as_deref().unwrap().contains("loading"));
        s.state = ListState::Failed("connection refused".into());
        let r = rows(&s);
        assert_eq!(r[0].label, UNREACHABLE);
        assert_eq!(
            r[0].confirm,
            Some(Activate::Command(REFRESH_COMMAND.into()))
        );
        assert!(note(&s).contains("connection refused"));
        s.state = ListState::Loaded(Vec::new());
        assert_eq!(rows(&s)[0].value.as_deref(), Some("none on files.invalid"));
        let bf = grid("Black Forest (north, Karlsruhe)", "32N");
        let island = grid("Isla Ficticia", "28R");
        s.state = ListState::Loaded(vec![bf.clone(), island.clone()]);
        s.cached = vec![bf.key()];
        s.riding = Some(island.spec.clone());
        let r = rows(&s);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].label, "Black Forest (north, Karlsruhe)");
        assert_eq!(r[0].value.as_deref(), Some("11000 km2, 2.0 GB, cached"));
        assert_eq!(
            r[0].confirm,
            Some(Activate::Ask(
                "world.open \"https://h.invalid/worlds/grid/v1/root.json#32N\"".into()
            ))
        );
        assert!(r[1].value.as_deref().unwrap().ends_with(" - riding"));
        assert!(s.lists(&island.spec) && !s.lists("liechtenstein@14"));
        for st in [
            ListState::Idle,
            ListState::Failed("x".into()),
            ListState::Loaded(vec![]),
        ] {
            s.state = st;
            assert!(rows(&s).iter().all(|r| !r.label.contains("No world")));
        }
    }

    /// A grid zone of the made-up test root with its block around the
    /// frame's origin.
    fn bf_zone() -> ListedWorld {
        let root = r#"{"signed": {"format": 1, "version": "v1", "created_unix_s": 1, "source": "t",
            "zones": [{"zone": "32N", "easting0": 454000, "northing0": 5414000,
              "name": "Black Forest (north, Karlsruhe)", "origin": [48.877, 8.373],
              "tile_size_m": 1000, "samples": 101, "blocks": ["32N/448/5408/16"]}],
            "manifests": []}}"#;
        ocw_worldstore::world_list::worlds_of_root(
            "https://h.invalid/worlds/grid/v1/root.json",
            root.as_bytes(),
        )
        .unwrap()
        .remove(0)
    }

    /// Spec 3.2.1 *Start point on the globe*: a pick inside a built zone
    /// gives *Ride from here* with the point in the zone's metres (the
    /// desktop's `--start X,Z`, the browser's `near=`), the road's name
    /// once known; outside: *Not built yet* and no ride; without the
    /// list: nothing told. The pick's rows come first.
    #[test]
    fn a_picked_point_rides_from_there_or_is_not_built() {
        let bf = bf_zone();
        let ListedArea::Blocks { frame, .. } = bf.area.clone().unwrap() else {
            panic!()
        };
        let (lat, lon) = frame.unproject([2500.0, -1200.0]);
        let mut s = StreamedWorlds {
            host: "h.invalid".into(),
            state: ListState::Loaded(vec![bf.clone()]),
            ..Default::default()
        };
        let p = StartPick::at(s.worlds(), true, lat, lon);
        assert!(p.rideable());
        let line = p.ride_line().unwrap();
        assert_eq!(
            line,
            "world.open \"https://h.invalid/worlds/grid/v1/root.json#32N\" --start 2500,-1200"
        );
        s.pick = Some(p.clone());
        let r = rows(&s);
        assert_eq!(r[0].label, START_POINT);
        assert!(r[0].value.as_deref().unwrap().ends_with(" E"), "{:?}", r[0]);
        assert_eq!(r[1].label, RIDE_FROM_HERE);
        assert_eq!(r[1].confirm, Some(Activate::Ask(line)));
        assert_eq!(r[2].label, "Black Forest (north, Karlsruhe)");
        // The road, once the app knows it.
        let mut known = p.clone();
        if let PickPlace::Built { road, .. } = &mut known.place {
            *road = Some(RoadNear {
                name: Some("Hauptstrasse".into()),
                distance_m: 42.0,
                lat,
                lon,
            });
        }
        assert_eq!(
            pick_rows(&known, &Default::default())[0].value.as_deref(),
            Some("Hauptstrasse, 42 m off")
        );
        assert!(
            known
                .bar_text(ocw_render::hud::Units::Metric)
                .contains("Hauptstrasse")
        );
        // Paris: not built, no ride row.
        // Its roads known, none near: said, no ride.
        let none = StartPick {
            place: PickPlace::NoRoad {
                title: bf.title.clone(),
            },
            ..p.clone()
        };
        assert_eq!((none.ride_line(), none.rideable()), (None, false));
        let r = pick_rows(&none, &Default::default());
        assert_eq!(r[1].confirm, Some(Activate::Disabled));
        assert!(r[1].value.as_deref().unwrap().contains("no road"));
        assert!(
            none.bar_text(ocw_render::hud::Units::Metric)
                .contains(NO_ROAD_NEAR)
        );
        let out = StartPick::at(s.worlds(), true, 48.86, 2.35);
        assert_eq!(out.place, PickPlace::NotBuilt);
        assert_eq!(out.ride_line(), None);
        s.pick = Some(out.clone());
        let r = rows(&s);
        assert_eq!(r[0].label, NOT_BUILT);
        assert_eq!(r[0].confirm, None);
        assert!(r.iter().all(|r| r.label != RIDE_FROM_HERE));
        assert!(
            out.bar_text(ocw_render::hud::Units::Metric)
                .starts_with("Not built yet")
        );
        // No list (offline, the last list not kept either): cannot tell.
        let unknown = StartPick::at(&[], false, lat, lon);
        assert_eq!(unknown.place, PickPlace::Unknown);
        assert_eq!(pick_rows(&unknown, &Default::default()).len(), 1);
        // The browser's page of the pick starts near the point.
        assert_eq!(
            page_query_at(
                "?name=Ada",
                &bf.spec,
                Some(StartAt::Local([2500.0, -1200.0]))
            ),
            "?name=Ada&world=https%3A%2F%2Fh.invalid%2Fworlds%2Fgrid%2Fv1%2Froot.json%2332N&free=1&near=2500,-1200"
        );
        assert_eq!(lat_lon_label(-33.9, -70.5), "33.9000 S, 70.5000 W");
    }

    /// A package and an earth start at the picked place too, never at a
    /// random road: the package by `--at LAT,LON` (its metres are known
    /// once it is open), the earth by its spec.
    #[test]
    fn every_pick_carries_its_place() {
        use ocw_worldstore::world_list::StartAt;
        let pkg = ListedWorld {
            title: "Andorra".into(),
            kind: ListedKind::Package {
                id: "europe/andorra".into(),
                version: 27,
            },
            spec: "https://h.invalid/worlds/pkg/europe/andorra/27/manifest.json".into(),
            area: Some(ListedArea::Bounds([42.43, 1.41, 42.66, 1.79])),
            ..grid("Andorra", "31N")
        };
        let p = StartPick::at(std::slice::from_ref(&pkg), true, 42.5078, 1.5218);
        let line = p.ride_line().unwrap();
        assert_eq!(
            line,
            format!("world.open \"{}\" --at 42.507800,1.521800", pkg.spec)
        );
        let r = pick_rows(&p, &Default::default());
        assert_eq!(r[1].label, RIDE_FROM_HERE);
        assert!(!format!("{r:?}").contains("random"));
        assert!(
            !p.bar_text(ocw_render::hud::Units::Metric)
                .contains("random")
        );
        assert!(
            page_query_at("", &pkg.spec, Some(StartAt::LatLon(42.5078, 1.5218)))
                .ends_with("&free=1&at=42.507800,1.521800")
        );
        let earth = ListedWorld {
            kind: ListedKind::Earth {
                version: "2026.12.21.3".into(),
                zone: "31N".into(),
            },
            spec: "https://h.invalid/worlds/earth/versions/2026.12.21.3.json".into(),
            ..pkg
        };
        let p = StartPick::at(std::slice::from_ref(&earth), true, 42.5078, 1.5218);
        let PickPlace::Built { spec, start, .. } = &p.place else {
            panic!("{p:?}")
        };
        assert!(start.is_none() && spec.starts_with(&earth.spec));
        assert_eq!(
            ocw_worldstore::stream::grid::source_of(spec).unwrap().start,
            Some((42.5078, 1.5218))
        );
        let s = StreamedWorlds {
            riding: Some(spec.clone()),
            ..Default::default()
        };
        assert!(s.is_riding(&earth));
    }

    /// A pick on a page that joined a shared ride by a link or in a room
    /// leaves it: with `join=` kept the page went back to that ride and
    /// the pick did nothing.
    #[test]
    fn a_pick_leaves_the_joined_ride_behind() {
        let q = page_query_at(
            "?join=ocw%3A%2F%2Fx&room=evening&route-from-server=1&at=1,2&name=Ada",
            "a@1",
            Some(StartAt::Local([1.0, 2.0])),
        );
        assert_eq!(q, "?name=Ada&world=a%401&free=1&near=1,2");
    }

    /// The last list is shown while the server does not answer, and said
    /// to be the last one.
    #[test]
    fn a_stale_list_is_marked() {
        let mut s = StreamedWorlds {
            state: ListState::Failed("offline".into()),
            last: vec![bf_zone()],
            stale: Some("20 Dec 2026, 14:05 UTC".into()),
            ..Default::default()
        };
        let r = status_rows(&s);
        assert_eq!(r[0].label, STALE);
        assert!(r[0].value.as_deref().unwrap().contains("20 Dec 2026"));
        assert_eq!(
            r[0].confirm,
            Some(Activate::Command(REFRESH_COMMAND.into()))
        );
        s.state = ListState::Loaded(s.last.clone());
        assert_eq!(status_rows(&s).len(), 1);
        s.stale = None;
        assert!(status_rows(&s).is_empty());
    }

    /// Offline after a list was loaded: the globe keeps its worlds.
    #[test]
    fn the_globe_keeps_the_last_list_offline() {
        let mut s = StreamedWorlds {
            last: vec![bf_zone()],
            state: ListState::Failed("offline".into()),
            ..Default::default()
        };
        assert_eq!(s.globe_worlds().len(), 1);
        assert!(s.worlds().is_empty());
        s.state = ListState::Loaded(Vec::new());
        assert!(s.globe_worlds().is_empty());
    }

    /// Both apps' public list is the files site's catalogue.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn the_public_list_is_the_files_sites_catalogue() {
        assert_eq!(
            crate::public::PUBLIC_WORLD_LIST,
            ocw_worldstore::http::DEFAULT_CATALOGUE_URL
        );
    }

    /// The browser's page of a world keeps the page's own options.
    #[test]
    fn the_browser_opens_the_worlds_page() {
        assert_eq!(
            page_query(
                "?bots=3&world=liechtenstein&route=vaduz-malbun&name=Ada",
                "https://h.invalid/worlds/grid/v1/root.json#32N"
            ),
            "?bots=3&name=Ada&world=https%3A%2F%2Fh.invalid%2Fworlds%2Fgrid%2Fv1%2Froot.json%2332N&free=1"
        );
        assert_eq!(page_query("", "a@1"), "?world=a%401&free=1");
    }

    /// A fetched list (an in-memory site) becomes the rows.
    #[test]
    fn a_fetched_list_becomes_rows() {
        let root = r#"{"signed": {"format": 1, "version": "v1", "created_unix_s": 1, "source": "t",
            "zones": [{"zone": "32N", "easting0": 0, "northing0": 0, "name": "Black Forest (north, Karlsruhe)",
              "origin": [48.8, 8.3], "tile_size_m": 1000, "samples": 101, "blocks": ["32N/400/5360/16"]}],
            "manifests": []}}"#;
        let list = ListFetch::new("https://h.invalid/worlds/catalogue.json")
            .run(|u: &str| match u {
                "https://h.invalid/worlds/grid/latest" => Answer::Body(b"v1".to_vec()),
                "https://h.invalid/worlds/grid/v1/root.json" => Answer::Body(root.into()),
                _ => Answer::Missing,
            })
            .unwrap();
        let s = StreamedWorlds {
            host: "h.invalid".into(),
            state: ListState::Loaded(list.worlds),
            ..Default::default()
        };
        let r = rows(&s);
        assert_eq!(r[0].label, "Black Forest (north, Karlsruhe)");
        assert_eq!(r[0].value.as_deref(), Some("256 km2"));
    }
}
