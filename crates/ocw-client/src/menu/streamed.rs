//! World → Change world's streamed worlds (spec 3.2.1 *World menu*, 4.7.4),
//! the same in both apps: the worlds the server offers
//! ([`ocw_worldstore::world_list`]), one row per region with its area,
//! size and whether it is cached here, each selectable (after "Change the
//! ride?"); while the list loads a row says so, and when the server does
//! not answer a row offers a retry – the worlds already cached stay
//! listed by the app beside it, the menu never waits.
//!
//! The rows' lines are console commands both apps have:
//! [`OPEN_COMMAND`] (`world.open SPEC [--start X,Z]`: the desktop switches
//! the ride – in a shared session the host's `WorldRequest`; the browser
//! opens the page of that world) and [`REFRESH_COMMAND`] (fetch the list
//! again).
//!
//! **A start point on the globe** (spec 3.2.1 *Start point on the
//! globe*): the globe beside the page marks the listed worlds' built
//! areas; a point picked on it becomes a [`StartPick`] – inside a built
//! area its place in that world's metres (and the road it snaps to when
//! the app knows the roads there), else "Not built yet" – shown as the
//! first rows of the list ([`pick_rows`]) with *Ride from here*:
//! `world.open SPEC --start X,Z`, a free ride from the road nearest that
//! point, heading the way the road allows.

use ocw_worldstore::world_list::{ListedWorld, locate};

use super::pages::{Activate, Row, info_row, short_label};

/// `world.open SPEC`: ride the streamed world `SPEC` (a free ride).
pub const OPEN_COMMAND: &str = "world.open";
/// `world.list-refresh`: fetch the server's world list again.
pub const REFRESH_COMMAND: &str = "world.list-refresh";
/// The row when the server's list could not be fetched.
pub const UNREACHABLE: &str = "Could not reach the world list - retry";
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
/// The row of a package world's point (its metres are known once open).
pub const RIDE_THIS_WORLD: &str = "Ride this world";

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
    /// In a listed world: its spec and title, the point in its metres
    /// (`None`: a package, whose metres are known once it is open) and
    /// the road it snaps to, if known.
    Built {
        spec: String,
        title: String,
        xz: Option<[f64; 2]>,
        road: Option<RoadNear>,
    },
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
            Some((i, xz)) => PickPlace::Built {
                spec: worlds[i].spec.clone(),
                title: worlds[i].title.clone(),
                xz,
                road: None,
            },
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
            PickPlace::Built { spec, xz, .. } => Some(open_line_at(spec, *xz)),
            _ => None,
        }
    }

    /// What the globe's bar says about it.
    pub fn bar_text(&self) -> String {
        let at = lat_lon_label(self.lat, self.lon);
        match &self.place {
            PickPlace::Built {
                title,
                road: Some(r),
                ..
            } => format!(
                "{title}: start on {} ({}) - Ride from here",
                road_label(r),
                at
            ),
            PickPlace::Built {
                title, xz: None, ..
            } => {
                format!("{title} ({at}): a random road of this world")
            }
            PickPlace::Built { title, .. } => {
                format!("{title}: start on the road nearest {at} - Ride from here")
            }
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
pub fn road_label(r: &RoadNear) -> String {
    let name = r.name.as_deref().unwrap_or("an unnamed road");
    if r.distance_m < 5.0 {
        name.to_owned()
    } else if r.distance_m < 1000.0 {
        format!("{name}, {:.0} m off", r.distance_m)
    } else {
        format!("{name}, {:.1} km off", r.distance_m / 1000.0)
    }
}

/// The line that rides `spec` from the road nearest `xz` (its metres; a
/// random road without): `world.open "SPEC" --start X,Z`.
pub fn open_line_at(spec: &str, xz: Option<[f64; 2]>) -> String {
    match xz {
        Some([x, z]) => format!("{OPEN_COMMAND} \"{spec}\" --start {x:.0},{z:.0}"),
        None => format!("{OPEN_COMMAND} \"{spec}\""),
    }
}

/// The rows of a picked point, above the list: where it is and *Ride
/// from here* (inside a built world), or *Not built yet* (no ride).
pub fn pick_rows(p: &StartPick) -> Vec<Row> {
    let at = lat_lon_label(p.lat, p.lon);
    match &p.place {
        PickPlace::Built {
            spec,
            title,
            xz,
            road,
        } => {
            let line = open_line_at(spec, *xz);
            match xz {
                Some(_) => vec![
                    info_row(
                        START_POINT,
                        Some(match road {
                            Some(r) => short_label(&road_label(r), 30),
                            None => at,
                        }),
                    ),
                    Row {
                        label: RIDE_FROM_HERE.into(),
                        value: Some(short_label(title, 30)),
                        left: None,
                        right: None,
                        confirm: Some(Activate::Ask(line)),
                    },
                ],
                None => vec![
                    info_row(START_POINT, Some(at)),
                    Row {
                        label: RIDE_THIS_WORLD.into(),
                        value: Some(format!("{}, random start", short_label(title, 18))),
                        left: None,
                        right: None,
                        confirm: Some(Activate::Ask(line)),
                    },
                ],
            }
        }
        PickPlace::NotBuilt => vec![info_row(NOT_BUILT, Some(at))],
        PickPlace::Unknown => vec![info_row(START_POINT, Some("world list not loaded".into()))],
    }
}

/// What the rows show (with the app's cached worlds and the world ridden
/// now filled in).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StreamedWorlds {
    /// The site asked ("ocw-files.newk.it").
    pub host: String,
    pub state: ListState,
    /// Worlds cached here, by [`ListedWorld::key`] or spec.
    pub cached: Vec<String>,
    /// The spec of the world ridden now.
    pub riding: Option<String>,
    /// The point picked on the globe, if any (its rows come first).
    pub pick: Option<StartPick>,
    /// The last list that was loaded (kept when a later fetch fails: the
    /// globe still draws those worlds offline).
    pub last: Vec<ListedWorld>,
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

/// Two specs of the same world: equal, or a grid's root with and without
/// its zone (`…/root.json` is its first zone).
fn same_spec(a: &str, b: &str) -> bool {
    let strip = |s: &str| s.trim().trim_matches('"').to_string();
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

/// [`page_query`] starting near `near` (the world's metres X,Z: the
/// browser's `near=`, the road nearest it).
pub fn page_query_at(query: &str, spec: &str, near: Option<[f64; 2]>) -> String {
    const DROP: [&str; 10] = [
        "world",
        "route",
        "free",
        "near",
        "start",
        "server",
        "cert-hash",
        "together",
        "farview",
        "lean",
    ];
    let mut parts: Vec<String> = query
        .trim_start_matches('?')
        .split('&')
        .filter(|kv| !kv.is_empty())
        .filter(|kv| !DROP.contains(&kv.split('=').next().unwrap_or_default()))
        .map(str::to_owned)
        .collect();
    parts.push(format!("world={}", encode(spec)));
    parts.push("free=1".into());
    if let Some([x, z]) = near {
        parts.push(format!("near={x:.0},{z:.0}"));
    }
    format!("?{}", parts.join("&"))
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
    let mut out = s.pick.as_ref().map(pick_rows).unwrap_or_default();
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
/// picks are located in): the retry row when the list did not come.
pub fn status_rows(s: &StreamedWorlds) -> Vec<Row> {
    match &s.state {
        ListState::Failed(_) => list_rows(s),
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
            pick_rows(&known)[0].value.as_deref(),
            Some("Hauptstrasse, 42 m off")
        );
        assert!(known.bar_text().contains("Hauptstrasse"));
        // Paris: not built, no ride row.
        let out = StartPick::at(s.worlds(), true, 48.86, 2.35);
        assert_eq!(out.place, PickPlace::NotBuilt);
        assert_eq!(out.ride_line(), None);
        s.pick = Some(out.clone());
        let r = rows(&s);
        assert_eq!(r[0].label, NOT_BUILT);
        assert_eq!(r[0].confirm, None);
        assert!(r.iter().all(|r| r.label != RIDE_FROM_HERE));
        assert!(out.bar_text().starts_with("Not built yet"));
        // No list (offline, the last list not kept either): cannot tell.
        let unknown = StartPick::at(&[], false, lat, lon);
        assert_eq!(unknown.place, PickPlace::Unknown);
        assert_eq!(pick_rows(&unknown).len(), 1);
        // The browser's page of the pick starts near the point.
        assert_eq!(
            page_query_at("?name=Ada", &bf.spec, Some([2500.0, -1200.0])),
            "?name=Ada&world=https%3A%2F%2Fh.invalid%2Fworlds%2Fgrid%2Fv1%2Froot.json%2332N&free=1&near=2500,-1200"
        );
        assert_eq!(lat_lon_label(-33.9, -70.5), "33.9000 S, 70.5000 W");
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
