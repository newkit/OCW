//! World → Change world's streamed worlds (spec 3.2.1 *World menu*, 4.7.4),
//! the same in both apps: the worlds the server offers
//! ([`ocw_worldstore::world_list`]), one row per region with its area,
//! size and whether it is cached here, each selectable (after "Change the
//! ride?"); while the list loads a row says so, and when the server does
//! not answer a row offers a retry – the worlds already cached stay
//! listed by the app beside it, the menu never waits.
//!
//! The rows' lines are console commands both apps have:
//! [`OPEN_COMMAND`] (`world.open SPEC`: the desktop switches the ride –
//! in a shared session the host's `WorldRequest`; the browser opens the
//! page of that world) and [`REFRESH_COMMAND`] (fetch the list again).

use ocw_worldstore::world_list::ListedWorld;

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
}

impl StreamedWorlds {
    /// The listed worlds (none while loading or after a failure).
    pub fn worlds(&self) -> &[ListedWorld] {
        match &self.state {
            ListState::Loaded(w) => w,
            _ => &[],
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

/// "11 000 km2, 2.0 GB, cached - riding".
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

/// The rows: one per world, or the state of the list.
pub fn rows(s: &StreamedWorlds) -> Vec<Row> {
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

/// The page's note about the list ("From ocw-files.newk.it: …").
pub fn note(s: &StreamedWorlds) -> String {
    match &s.state {
        ListState::Failed(why) => format!(
            "The world list of {} did not answer ({}). Worlds cached here are still listed.",
            s.host,
            short_label(why, 60)
        ),
        _ => format!(
            "Streamed worlds of {}: Confirm rides one (streamed as you ride, cached for later).",
            s.host
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_worldstore::world_list::{Answer, ListFetch, ListedKind};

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
        assert_eq!(r[0].value.as_deref(), Some("11 000 km2, 2.0 GB, cached"));
        assert_eq!(
            r[0].confirm,
            Some(Activate::Ask(format!(
                "world.open \"https://h.invalid/worlds/grid/v1/root.json#32N\""
            )))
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
