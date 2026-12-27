//! The public server (spec 11.5 *The public server as the default*, 11.6
//! Q1): the game server every app offers first – since 11.6 Q1 (b) the
//! deploy server (`ocw.newk.it`, HTTPS on the standard port 443). Bevy-free and wasm-safe; no network here – the apps fetch
//! the join info themselves.
//!
//! - [`PUBLIC_JOIN_INFO`] / [`PUBLIC_VOICE`]: the one place the address is
//!   written in the Rust code (the kiosk scripts, the browser page and the
//!   preview site carry the same text; a test keeps them equal).
//! - [`SETTING`] (`net.public_server`): `default` (this constant), `off`
//!   (no public server: the rows and `join public` go away) or another
//!   join info URL (`https://…/join.json`) – changed or cleared without a
//!   rebuild.
//! - [`PUBLIC_ACCOUNT_SERVER`] (spec 9.2 H3): the accounts service on the
//!   same host (`/id`), the sign-in both apps use by default;
//!   [`ACCOUNT_SETTING`] (`account.server`, desktop) changes or clears it
//!   ([`resolve_account`]), the browser page's `config.json` names it
//!   (`signin`).
//! - [`Server`] (the setting `net.server`, desktop): `production` (the default)
//!   or `testing` – the test server beside it (`ocw-test.newk.it`,
//!   spec 11.6.1). It decides what `default` means for `net.public_server`
//!   and `account.server`, so the ride server and the sign-in server always
//!   change together; an explicit URL, `--join`, `--account-server` or
//!   `OCW_ACCOUNT_SERVER` still wins. No ports are written anywhere: the
//!   server's join info names them.
//! - [`JoinInfo::parse`]: the server's `/join.json` (untrusted: only
//!   checked values come out), as the kiosk reads it.
//! - [`match_world`]: is the server's world installed here – by its
//!   SHA-256, else by the manifest's id and version, as the kiosk checks.

use std::path::{Path, PathBuf};

/// The public server's join info (spec 11.5 *Join info*; the deploy
/// server of 11.6, its HTTPS on the standard port 443).
pub const PUBLIC_JOIN_INFO: &str = "https://ocw.newk.it/join.json";
/// The public server's voice (LiveKit's WebSocket behind the same HTTPS
/// port, spec 11.6); the server's grants name it, so the apps need it
/// only where a page names its voice server (the browser's `config.json`).
pub const PUBLIC_VOICE: &str = "wss://ocw.newk.it";
/// The public accounts service (spec 9.2 H3; the issuer of its tokens and
/// the base of its endpoints, the deploy server's `/id`): the sign-in both
/// apps use unless told otherwise (the browser's preview site carries the
/// same text; a test keeps them equal).
/// The issuer is an identity compared exactly in tokens and discovery. Until
/// 2026-12-17 it carried the old port (`https://ocw.newk.it:44433/id`); the
/// server answers both now, each request in the name of the issuer its
/// Host names, and the apps use this one ([`migrate_issuer`] rewrites a
/// saved old one; spec 11.6).
pub const PUBLIC_ACCOUNT_SERVER: &str = "https://ocw.newk.it/id";
/// The public server's world list (World → Change world, spec 3.2.1): the
/// files site's signed world catalogue, its grid beside it
/// (`ocw_worldstore::world_list`); another server's list is beside its
/// join info.
pub const PUBLIC_WORLD_LIST: &str = "https://ocw-files.newk.it/worlds/catalogue.json";
/// The desktop's setting that changes or clears [`PUBLIC_ACCOUNT_SERVER`].
pub const ACCOUNT_SETTING: &str = "account.server";
/// The test server's join info, voice and accounts service (spec 11.6.1: a
/// second environment on the deploy server's machine; open to anyone with
/// the link, its home page says "Test server").
pub const TESTING_JOIN_INFO: &str = "https://ocw-test.newk.it/join.json";
pub const TESTING_VOICE: &str = "wss://ocw-test.newk.it";
pub const TESTING_ACCOUNT_SERVER: &str = "https://ocw-test.newk.it/id";
/// The desktop's setting that picks the server `default` means.
pub const SERVER_SETTING: &str = "net.server";

/// Which server `default` names: the public one or the test server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Server {
    #[default]
    Production,
    Testing,
}

impl Server {
    /// The setting's value: `production` or `testing` (also `test`).
    pub fn parse(text: &str) -> Option<Server> {
        match text.trim().to_ascii_lowercase().as_str() {
            "production" => Some(Server::Production),
            "testing" | "test" => Some(Server::Testing),
            _ => None,
        }
    }

    pub fn join_info(self) -> &'static str {
        match self {
            Server::Production => PUBLIC_JOIN_INFO,
            Server::Testing => TESTING_JOIN_INFO,
        }
    }

    pub fn account_server(self) -> &'static str {
        match self {
            Server::Production => PUBLIC_ACCOUNT_SERVER,
            Server::Testing => TESTING_ACCOUNT_SERVER,
        }
    }
}

static SELECTED: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Picks the server `default` names, once at the start (the desktop reads
/// the setting `server` there); nothing else changes it.
pub fn select(server: Server) {
    SELECTED.store(
        matches!(server, Server::Testing) as u8,
        std::sync::atomic::Ordering::Relaxed,
    );
}

/// The server picked by [`select`] (production until then).
pub fn selected() -> Server {
    if SELECTED.load(std::sync::atomic::Ordering::Relaxed) == 1 {
        Server::Testing
    } else {
        Server::Production
    }
}

/// What `default` means for the ride server: [`selected`]'s join info.
pub fn default_join_info() -> &'static str {
    selected().join_info()
}

/// What `default` means for the accounts server.
pub fn default_account_server() -> &'static str {
    selected().account_server()
}

/// The fallback for a join's missing world when neither the join info
/// (`world_manifest`) nor the signed world catalogue offers it (spec 4.7.1
/// *Download on join*, Q4 (a), Q5 (c)): the browser preview's published
/// worlds, signed by the web preview's root, in `world-builder publish`'s
/// layout (`<id>/<version>/manifest.json`). The download takes it only if
/// its manifest names the server's package SHA-256 (before any package
/// byte). Added 2026-12-06: the deploy server names no manifest and the
/// files site had no catalogue yet, so a desktop without the server's
/// world could not join the public server.
pub const PUBLIC_WORLD_MIRROR: &str = "https://newkit.github.io/OCW/worlds/";
/// The setting that changes or clears [`PUBLIC_JOIN_INFO`].
pub const SETTING: &str = "net.public_server";
/// The largest join info read: about 600 bytes and as much for each room; a
/// list cut off would read as no answer.
pub const MAX_JOIN_INFO_BYTES: u64 = 262_144;
/// Seconds to wait for the join info.
pub const FETCH_TIMEOUT_S: u64 = 10;

/// The join info URL `net.public_server` names: `default` (or empty) →
/// [`PUBLIC_JOIN_INFO`], `off` / `none` → none, an `https://` URL (or
/// `http://` on this computer: a local test server's `--join-http`) → it.
pub fn resolve(setting: &str) -> Result<Option<String>, String> {
    resolve_for(selected(), setting)
}

/// [`resolve`] with `default` meaning `server`'s join info.
pub fn resolve_for(server: Server, setting: &str) -> Result<Option<String>, String> {
    // A setting saved before 2026-12-17 still names the old port 44433.
    let s = &ocw_worldstore::catalogue::drop_legacy_port(setting.trim());
    match s.to_ascii_lowercase().as_str() {
        "" | "default" => Ok(Some(server.join_info().to_owned())),
        "off" | "none" => Ok(None),
        _ if valid_url(s) || valid_manifest_url(s) => Ok(Some(s.to_owned())),
        _ => Err(format!(
            "{SETTING}: {s:?} is not default, off or an https:// join info URL"
        )),
    }
}

/// The accounts server `account.server` (or `--account-server`, the
/// browser's `auth=`) names: `default` (or empty) →
/// [`PUBLIC_ACCOUNT_SERVER`], `off` / `none` → none (sign-in off, riding
/// anonymously), an `https://` URL (or `http://` on the loopback address,
/// for development) → it, without a trailing `/`.
pub fn resolve_account(setting: &str) -> Result<Option<String>, String> {
    resolve_account_for(selected(), setting)
}

/// [`resolve_account`] with `default` meaning `server`'s accounts service.
pub fn resolve_account_for(server: Server, setting: &str) -> Result<Option<String>, String> {
    let s = setting.trim().trim_end_matches('/');
    // A saved setting with the old issuer is migrated (spec 11.6).
    let s = migrate_issuer(s);
    let s = s.as_str();
    match s.to_ascii_lowercase().as_str() {
        "" | "default" => Ok(Some(server.account_server().to_owned())),
        "off" | "none" => Ok(None),
        _ if valid_account_url(s) => Ok(Some(s.to_owned())),
        _ => Err(format!(
            "{ACCOUNT_SETTING}: {s:?} is not default, off or an https:// accounts server URL"
        )),
    }
}

/// [`resolve_account`], a bad value counting as `default`.
pub fn resolve_account_or_default(setting: &str) -> Option<String> {
    resolve_account(setting).unwrap_or_else(|_| Some(default_account_server().to_owned()))
}

/// An accounts server's URL: `https://`, or `http://` on the loopback
/// address (a development issuer, e.g. `ocw-test-issuer`); no query.
pub fn valid_account_url(s: &str) -> bool {
    let loopback = ["http://127.0.0.1", "http://localhost", "http://[::1]"]
        .iter()
        .any(|p| {
            s.strip_prefix(p)
                .is_some_and(|r| r.is_empty() || r.starts_with([':', '/']))
        });
    (valid_url(s) || loopback)
        && s.len() < 300
        && !s.contains(|c: char| c.is_whitespace() || c == '"' || c.is_control())
        && !s.contains(['?', '#'])
}

/// [`resolve`], a bad value counting as `default` (the registry checks it
/// when it is set).
pub fn resolve_or_default(setting: &str) -> Option<String> {
    resolve(setting).unwrap_or_else(|_| Some(default_join_info().to_owned()))
}

fn valid_url(s: &str) -> bool {
    s.strip_prefix("https://").is_some_and(|rest| {
        let host = rest.split(['/', '?', '#']).next().unwrap_or("");
        !host.is_empty()
            && rest.len() < 300
            && !s.contains(|c: char| c.is_whitespace() || c == '"' || c.is_control())
    })
}

/// The files host (`host:port`) a selected server's worlds come from,
/// trusted for downloads and streaming like the built-in hosts (spec
/// 4.7.4 *Stream on join*): the authority of its join info. The
/// production server's files host is already in `DEFAULT_HOSTS`, so
/// production adds nothing.
pub fn trusted_files_host(server: Server) -> Option<String> {
    match server {
        Server::Production => None,
        Server::Testing => {
            let rest = server.join_info().split_once("://")?.1;
            let authority = rest.split(['/', '?', '#']).next()?;
            Some(authority.to_ascii_lowercase())
        }
    }
}

/// The hosts worlds may be fetched from: the built-in list, the selected
/// server's files host ([`trusted_files_host`]) and `worlds.extra_hosts`.
#[cfg(not(target_arch = "wasm32"))]
pub fn world_hosts_for(server: Server, extra: &str) -> ocw_worldstore::http::HostList {
    let list = ocw_worldstore::http::HostList::builtin();
    match trusted_files_host(server) {
        Some(h) => list.with_extra(&h).with_extra(extra),
        None => list.with_extra(extra),
    }
}

/// [`world_hosts_for`] the server `net.server` selected at the start.
#[cfg(not(target_arch = "wasm32"))]
pub fn world_hosts(extra: &str) -> ocw_worldstore::http::HostList {
    world_hosts_for(selected(), extra)
}

/// The old issuers (with the port 44433, until 2026-12-17) → the current
/// ones: `https://ocw.newk.it:44433/id` → [`PUBLIC_ACCOUNT_SERVER`], the
/// test server's likewise (a trailing `/` is kept). Any other issuer is
/// returned unchanged, so the exact comparison against a truly different
/// issuer still fails. Apps call it for a saved setting, session or login.
pub fn migrate_issuer(issuer: &str) -> String {
    let (base, slash) = match issuer.strip_suffix('/') {
        Some(b) => (b, "/"),
        None => (issuer, ""),
    };
    for current in [PUBLIC_ACCOUNT_SERVER, TESTING_ACCOUNT_SERVER] {
        if base == ocw_worldstore::catalogue::with_legacy_port(current) {
            return format!("{current}{slash}");
        }
    }
    issuer.to_owned()
}

/// The old form of a current issuer ([`migrate_issuer`]'s inverse), for the
/// keyring entry an older app kept the session under.
pub fn legacy_issuer(issuer: &str) -> Option<String> {
    [PUBLIC_ACCOUNT_SERVER, TESTING_ACCOUNT_SERVER]
        .contains(&issuer)
        .then(|| ocw_worldstore::catalogue::with_legacy_port(issuer))
}

/// The server's host for people: `ocw.newk.it` (the port left out:
/// `https://ocw.newk.it/join.json` → `ocw.newk.it`; an IPv6
/// address keeps its brackets).
pub fn host_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    if authority.starts_with('[') {
        return authority
            .find(']')
            .map_or(authority, |end| &authority[..=end]);
    }
    match authority.rsplit_once(':') {
        Some((host, port))
            if !host.is_empty() && !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) =>
        {
            host
        }
        _ => authority,
    }
}

/// The row of the Join page and of *Open rooms*: "Public server
/// (ocw.newk.it)".
pub fn label(url: &str) -> String {
    if host_of(url) == host_of(TESTING_JOIN_INFO) {
        return format!("Test server ({})", host_of(url));
    }
    format!("Public server ({})", host_of(url))
}

/// What a server's `/join.json` says (spec 11.5 *Join info*).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct JoinInfo {
    /// The link the desktop joins: `join` (`ocw://IPV4?cert=…&world=…`,
    /// QUIC), else the WebTransport URL with the current certificate hash.
    pub link: String,
    /// The world's id (`liechtenstein`), its version and SHA-256; `None`:
    /// a test route (no package needed).
    pub world: Option<String>,
    pub world_version: Option<u64>,
    pub world_sha256: Option<String>,
    /// A manifest URL to stream or download the world from
    /// (`world_manifest`, `ocw-server --world-manifest-url`, spec 4.7.1
    /// W1): `https://`, or `http://` on this computer (a test site).
    pub world_manifest: Option<String>,
    /// A grid world's version label (`world_grid_version`, spec 4.7.4
    /// S-3c): the server rides that version of the streamed grid
    /// (`world` is `grid/<zone>`, `world_sha256` its root's SHA-256);
    /// [`JoinInfo::grid_root_url`] says where it is.
    pub world_grid_version: Option<String>,
    /// The earth root the session rides (spec 4.7.5 *E4c – built*, W7;
    /// named by the server from E4d on, optional until then): its version
    /// (`earth_version`, "2026.12.21.3"), the SHA-256 of its root file
    /// (`earth_root_sha256`) and where the earth folder's `root.json` is
    /// (`earth_root`; default `<origin>/worlds/earth/root.json` on the
    /// join info's site). [`JoinInfo::earth_root_url`] says what to open.
    pub earth_version: Option<String>,
    pub earth_root_sha256: Option<String>,
    pub earth_root: Option<String>,
    /// The server's rooms (`rooms[]`, spec 6.2 *Rooms*), each with its
    /// own world and manifest; empty for a server without rooms.
    pub rooms: Vec<RoomInfo>,
    /// Where the session's riders start, as a place (`start`, spec 4.7.5
    /// E6: a join names a start, not a world's id); `None` from older
    /// servers and test routes.
    pub start: Option<StartPlace>,
    /// The route the server rides (its name; a test route's of a server
    /// without a world).
    pub route: Option<String>,
    /// `route` is only a name (`route_from_server`): the server holds the
    /// route and sends it in its Welcome – never looked up locally.
    pub route_from_server: bool,
    pub voice: Option<String>,
    /// The browsers' way in: the WebTransport URL (`https://IPV4:PORT`)
    /// and the current certificate hashes (hex SHA-256), when it names
    /// them (a browser's rejoin connects to these, spec 6.2 *Rejoin*).
    pub webtransport: Option<String>,
    pub cert_hashes: Vec<String>,
    /// This room's riders now, whether it takes no more, and whether a
    /// joining rider may start at a place of their own (`riders`, `full`,
    /// `any_start`; older servers say none of them).
    pub riders: Option<usize>,
    pub full: bool,
    pub any_start: bool,
}

/// The id of the server's own room (spec 6.2 *Rooms*).
pub const MAIN_ROOM: &str = "main";

impl JoinInfo {
    /// Parses the join info; only values of the expected form are taken
    /// (as the kiosk's reader: no quotes, spaces or control characters).
    pub fn parse(json: &str) -> Result<Self, String> {
        let v: serde_json::Value =
            serde_json::from_str(json).map_err(|e| format!("not JSON ({e})"))?;
        let obj = v.as_object().ok_or("not a join info object")?;
        let text = |k: &str| obj.get(k).and_then(|v| v.as_str()).map(str::trim);
        let linkish = |s: &str| {
            !s.is_empty()
                && s.len() <= 1000
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "._~:/?&=%@,+[]-".contains(c))
        };
        let world = text("world").filter(|w| {
            !w.is_empty()
                && w.len() <= 100
                && w.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
                && w.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "/_.-".contains(c))
        });
        let world_version = match obj.get("world_version") {
            Some(serde_json::Value::Number(n)) => n.as_u64(),
            Some(serde_json::Value::String(s)) => s.parse().ok(),
            _ => None,
        };
        let world_sha256 = text("world_sha256")
            .filter(|s| s.len() == 64 && s.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')));
        let hex64 =
            |s: &str| s.len() == 64 && s.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'));
        // Any name a person gave the route (spaces, `&`, `#`, umlauts):
        // %-encoded wherever it goes into a link.
        let route = text("route")
            .filter(|r| {
                !r.is_empty() && r.chars().count() <= 200 && !r.chars().any(char::is_control)
            })
            .map(str::to_owned);
        let route_from_server = route.is_some()
            && obj
                .get("route_from_server")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
        let web_url = text("webtransport").filter(|w| {
            w.strip_prefix("https://").is_some_and(|h| {
                !h.is_empty()
                    && h.chars()
                        .all(|c| c.is_ascii_alphanumeric() || ".:[]-".contains(c))
            })
        });
        let cert_hashes: Vec<String> = obj
            .get("cert_hashes")
            .and_then(|h| h.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|h| h.as_str())
                    .filter(|h| hex64(h))
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let mut link = text("join")
            .filter(|l| l.starts_with("ocw://") && l.contains('?') && linkish(l))
            .map(str::to_owned);
        if link.is_none() {
            let hash = obj
                .get("cert_hashes")
                .and_then(|h| h.as_array())
                .and_then(|h| h.first())
                .and_then(|h| h.as_str())
                .filter(|h| hex64(h));
            if let (Some(web), Some(hash)) = (web_url, hash) {
                // Every value %-encoded once (`JoinLink::parse` decodes
                // it once): a route "A & B #2" must not split the query or
                // cut the link at a fragment.
                let enc = ocw_protocol::join::query_encode;
                let mut l = format!("{web}?cert-hash={}", enc(hash));
                if let Some(w) = world {
                    let w = match world_version {
                        Some(v) => format!("{w}@{v}"),
                        None => w.to_owned(),
                    };
                    l.push_str(&format!("&world={}", enc(&w)));
                }
                if let Some(r) = &route {
                    l.push_str(&format!("&route={}", enc(r)));
                    if route_from_server {
                        l.push_str("&route-from-server=1");
                    }
                }
                link = Some(l);
            }
        }
        let link = link.ok_or(
            "no join link in it (neither join nor webtransport with cert_hashes)".to_string(),
        )?;
        Ok(Self {
            link,
            world: world.map(str::to_owned),
            world_version,
            world_sha256: world_sha256.map(str::to_owned),
            world_manifest: text("world_manifest")
                .filter(|u| valid_manifest_url(u))
                .map(ocw_worldstore::catalogue::drop_legacy_port),
            world_grid_version: text("world_grid_version")
                .filter(|v| ocw_world::grid::root::check_version(v).is_ok())
                .map(str::to_owned),
            earth_version: text("earth_version")
                .filter(|v| ocw_world::grid::earth::EarthVersion::parse(v).is_some())
                .map(str::to_owned),
            earth_root_sha256: text("earth_root_sha256")
                .filter(|s| hex64(s))
                .map(str::to_owned),
            earth_root: text("earth_root")
                .filter(|u| valid_manifest_url(u) && u.ends_with("/root.json"))
                .map(str::to_owned),
            rooms: obj
                .get("rooms")
                .and_then(|r| r.as_array())
                .map(|a| a.iter().filter_map(RoomInfo::parse).take(100).collect())
                .unwrap_or_default(),
            start: StartPlace::parse(obj.get("start")),
            route,
            route_from_server,
            voice: text("voice")
                .filter(|v| (v.starts_with("wss://") || v.starts_with("ws://")) && linkish(v))
                .map(ocw_worldstore::catalogue::drop_legacy_port),
            webtransport: web_url.map(str::to_owned),
            cert_hashes,
            // The server's own room leaves the number out while nobody is in
            // it. A server that says where a rider may start says the riders
            // too: none there is nobody, else it is not known. A number that
            // cannot be read, or one missing in `rooms[]`, is not known.
            riders: match obj.get("riders") {
                None => flag(obj, "any_start").then_some(0),
                Some(_) => riders_of(obj),
            },
            full: flag(obj, "full"),
            any_start: flag(obj, "any_start"),
        })
    }

    /// The server's rooms with its own (`main`, first): what the main join
    /// info says of itself and its `rooms[]`.
    pub fn open_rooms(&self) -> Vec<RoomInfo> {
        let main = RoomInfo {
            id: MAIN_ROOM.into(),
            title: None,
            state: "open".into(),
            start: self.start.clone(),
            world: self.world.clone(),
            world_version: self.world_version,
            world_manifest: self.world_manifest.clone(),
            route: self.route.clone(),
            earth: self.earth_version.is_some() || self.earth_root_sha256.is_some(),
            riders: self.riders,
            full: self.full,
            any_start: self.any_start,
        };
        std::iter::once(main)
            .chain(self.rooms.iter().cloned())
            .collect()
    }

    /// The manifest the world of `room` streams or downloads from: the
    /// room's entry of `rooms[]` (`world_manifest`), else for the main
    /// room (none, `main`, or a room the list does not name) the join
    /// info's own `world_manifest` – the answer of `/join.json?room=ID`
    /// names the room's world at the top already.
    pub fn manifest_for(&self, room: Option<&str>) -> Option<String> {
        let room = room.filter(|r| !r.is_empty() && *r != "main");
        if let Some(r) = room
            && let Some(entry) = self.rooms.iter().find(|e| e.id == r)
        {
            return entry.world_manifest.clone();
        }
        self.world_manifest.clone()
    }

    /// The server's world's manifest under `mirror`
    /// ([`PUBLIC_WORLD_MIRROR`]): only for a full manifest id
    /// (`europe/spain/tenerife`) with its version and SHA-256, so the
    /// download can be checked to be the server's build; `None` for an
    /// empty mirror.
    pub fn mirror_manifest(&self, mirror: &str) -> Option<String> {
        let id = self.world.as_deref()?;
        let version = self.world_version?;
        self.world_sha256.as_ref()?;
        if mirror.is_empty()
            || !id.contains('/')
            || id.split('/').any(|p| p.is_empty() || p == "." || p == "..")
        {
            return None;
        }
        let base = mirror.trim_end_matches('/');
        Some(format!("{base}/{id}/{version}/manifest.json"))
    }

    /// Where the server's grid world is (spec 4.7.4 *The join of a grid
    /// world*): `<origin>/worlds/grid/<version>/root.json#<zone>` on the
    /// origin of the join info `info_url` was fetched from (the files
    /// site serves the grid beside its join info); `None` for a package
    /// or a test route.
    pub fn grid_root_url(&self, info_url: &str) -> Option<String> {
        let version = self.world_grid_version.as_deref()?;
        let zone = self.world.as_deref().and_then(grid_zone);
        // The server's own `world_manifest`, when it names a grid's root
        // (the test server's stop-gap of 2026-12-13): it, with the zone.
        if let Some(m) = &self.world_manifest
            && m.ends_with(&format!("/{version}/root.json"))
        {
            return Some(match zone {
                Some(z) => format!("{m}#{z}"),
                None => m.clone(),
            });
        }
        grid_root_url(info_url, version, zone)
    }

    /// The earth root the session rides, pinned (spec 4.7.5 *E4c – built*,
    /// W7): `…/earth/versions/<earth_version>.json` when the join info
    /// names the version, else `…/earth/root.json` (the app then finds the
    /// version of `earth_root_sha256` along the roots' `previous` chain),
    /// with `#LAT,LON` of `start`; `None` when it names no earth.
    pub fn earth_root_url(&self, info_url: &str) -> Option<String> {
        if self.earth_version.is_none() && self.earth_root_sha256.is_none() {
            return None;
        }
        let root = match &self.earth_root {
            Some(r) => r.clone(),
            None => {
                let (scheme, rest) = info_url.split_once("://")?;
                let authority = rest.split(['/', '?', '#']).next()?;
                if authority.is_empty() || !matches!(scheme, "https" | "http") {
                    return None;
                }
                format!("{scheme}://{authority}/worlds/earth/root.json")
            }
        };
        let dir = root.strip_suffix("root.json")?;
        let file = match &self.earth_version {
            Some(v) => format!("{dir}versions/{v}.json"),
            None => root.clone(),
        };
        let start = self
            .start
            .as_ref()
            .map(|s| ocw_worldstore::stream::grid::start_suffix(s.lat, s.lon))
            .unwrap_or_default();
        Some(format!("{file}{start}"))
    }

    /// The SHA-256 of the earth root the session rides, if named: what
    /// the opened root must be (W7).
    pub fn earth_pin(&self) -> Option<ocw_world::manifest::Sha256Hash> {
        ocw_world::manifest::Hex::<32>::parse(self.earth_root_sha256.as_deref()?).ok()
    }

    /// `liechtenstein@10` (or the id alone); a grid world as
    /// `grid/32n, version V`.
    pub fn world_spec(&self) -> Option<String> {
        let w = self.world.as_ref()?;
        if let Some(v) = &self.world_grid_version {
            return Some(format!("{w}, version {v}"));
        }
        Some(match self.world_version {
            Some(v) => format!("{w}@{v}"),
            None => w.clone(),
        })
    }
}

/// The zone of a grid world's id (`grid/32n` → `32N`, spec 4.7.4 S-3c:
/// the server names a grid by its zone; since v9.97 also the zone of
/// `grid/32n/<area>`, [`ocw_world::grid::world_id`]), `None` for any other
/// id.
pub fn grid_zone(id: &str) -> Option<String> {
    id.starts_with("grid/")
        .then(|| ocw_world::grid::world_id_zone(id))
        .flatten()
}

/// A grid version's root on the site of `url` (any URL there: a join
/// info, a files site's page): `<scheme>://<authority>/worlds/grid/
/// <version>/root.json`, with `#<zone>` when known (spec 4.7.4 *The join
/// of a grid world*). `None` for a URL without scheme and host or a
/// version that is not a version's name.
pub fn grid_root_url(url: &str, version: &str, zone: Option<String>) -> Option<String> {
    ocw_world::grid::root::check_version(version).ok()?;
    let (scheme, rest) = url.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.is_empty() || !matches!(scheme, "https" | "http") {
        return None;
    }
    let zone = zone.map(|z| format!("#{z}")).unwrap_or_default();
    Some(format!(
        "{scheme}://{authority}/worlds/grid/{version}/root.json{zone}"
    ))
}

/// A start place of a join info or a room (spec 4.7.5 E6): degrees and
/// its name – only checked values.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StartPlace {
    pub lat: f64,
    pub lon: f64,
    pub name: Option<String>,
}

// Only finite values are taken: equality is total.
impl Eq for StartPlace {}

impl StartPlace {
    /// `{"lat": …, "lon": …, "name": …}`: a point on the globe, a name of
    /// at most 80 printable characters (else none).
    pub fn parse(v: Option<&serde_json::Value>) -> Option<Self> {
        let o = v?.as_object()?;
        let lat = o.get("lat")?.as_f64()?;
        let lon = o.get("lon")?.as_f64()?;
        if !((-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon)) {
            return None;
        }
        let name = o
            .get("name")
            .and_then(|n| n.as_str())
            .map(str::trim)
            .filter(|n| {
                !n.is_empty() && n.chars().count() <= 80 && !n.chars().any(char::is_control)
            })
            .map(str::to_owned);
        Some(Self { lat, lon, name })
    }

    /// "Vaduz (47.1410 N, 9.5210 E)", or the coordinates alone.
    pub fn label(&self) -> String {
        let at = crate::menu::streamed::lat_lon_label(self.lat, self.lon);
        match &self.name {
            Some(n) => format!("{n} ({at})"),
            None => at,
        }
    }
}

/// One room of the server's `rooms[]` (spec 6.2 *Rooms*): its id, world
/// and manifest URL – only checked values.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RoomInfo {
    pub id: String,
    /// Where its riders start (spec 4.7.5 E6).
    pub start: Option<StartPlace>,
    pub world: Option<String>,
    pub world_version: Option<u64>,
    pub world_manifest: Option<String>,
    /// What riders see it called.
    pub title: Option<String>,
    /// `open`, or `loading` (not open yet).
    pub state: String,
    /// The route it rides (`None`: a free ride).
    pub route: Option<String>,
    /// It rides the earth root (`earth_version`).
    pub earth: bool,
    /// See [`JoinInfo::riders`].
    pub riders: Option<usize>,
    pub full: bool,
    pub any_start: bool,
}

fn flag(o: &serde_json::Map<String, serde_json::Value>, k: &str) -> bool {
    o.get(k)
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
}

fn riders_of(o: &serde_json::Map<String, serde_json::Value>) -> Option<usize> {
    let n = o.get("riders")?.as_u64()?;
    Some(usize::try_from(n).unwrap_or(usize::MAX).min(100_000))
}

impl RoomInfo {
    /// Its name for people: the title, else the server's own room as the
    /// public ride, else its id.
    pub fn name(&self) -> String {
        match &self.title {
            Some(t) => t.clone(),
            None if self.id == MAIN_ROOM => crate::menu::rooms::MAIN_NAME.into(),
            None => self.id.clone(),
        }
    }

    /// The grid zone it rides (`32N`).
    pub fn grid_zone(&self) -> Option<String> {
        self.world.as_deref().and_then(grid_zone)
    }

    fn parse(v: &serde_json::Value) -> Option<Self> {
        let o = v.as_object()?;
        let text = |k: &str| o.get(k).and_then(|v| v.as_str()).map(str::trim);
        let id = text("id").filter(|id| {
            !id.is_empty()
                && id.len() <= 64
                && id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
        })?;
        Some(Self {
            id: id.to_owned(),
            world: text("world")
                .filter(|w| {
                    !w.is_empty()
                        && w.len() <= 100
                        && w.chars().all(|c| {
                            c.is_ascii_lowercase() || c.is_ascii_digit() || "/_.-".contains(c)
                        })
                })
                .map(str::to_owned),
            world_version: o.get("world_version").and_then(|v| v.as_u64()),
            world_manifest: text("world_manifest")
                .filter(|u| valid_manifest_url(u))
                .map(ocw_worldstore::catalogue::drop_legacy_port),
            start: StartPlace::parse(o.get("start")),
            title: text("title").and_then(|t| crate::room_wait::clean(t, 80)),
            state: text("state")
                .filter(|s| s.len() <= 20)
                .unwrap_or("open")
                .to_owned(),
            // Any route makes it a route room, whatever its name.
            route: text("route").filter(|r| !r.is_empty()).map(str::to_owned),
            earth: ["earth_version", "earth_root_sha256"]
                .iter()
                .any(|k| text(k).is_some_and(|v| !v.is_empty())),
            riders: riders_of(o),
            full: flag(o, "full"),
            any_start: flag(o, "any_start"),
        })
    }
}

/// A world manifest's URL from a join info: `https://` (pinned hosts are
/// checked when it is fetched), or `http://` on this computer (a local
/// test site, as `ocw_worldstore::http::HostList::check` allows).
pub fn valid_manifest_url(s: &str) -> bool {
    let loopback = ["http://127.0.0.1", "http://localhost", "http://[::1]"]
        .iter()
        .any(|p| s.strip_prefix(p).is_some_and(|r| r.starts_with([':', '/'])));
    (valid_url(s) || loopback)
        && s.len() < 500
        && !s.contains(|c: char| c.is_whitespace() || c == '"' || c.is_control())
}

/// `worlds.streaming` (spec 4.7.4 Q4 (a)): on (the default) streams a
/// joined server's missing world into the disk cache – the ride starts
/// once its first 5 km are there –, off downloads it whole first
/// ([`DOWNLOAD_ON_JOIN`]).
pub const STREAMING: &str = "worlds.streaming";

/// How a join gets a world that is not installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JoinWorldWay {
    /// Stream it from this manifest URL (`worlds.streaming` on).
    Stream(String),
    /// Download the whole package first (`worlds.streaming` off, or the
    /// rider asked for the download: *Download the world and join*, which
    /// keeps it for offline rides).
    Download,
}

/// The way for a missing world: `streaming` is the setting's value,
/// `manifest` the manifest found for it (the join info's, the catalogue's
/// or the mirror's), `explicit_download` the rider's *Download the world
/// and join*.
pub fn join_world_way(
    streaming: &str,
    manifest: Option<&str>,
    explicit_download: bool,
) -> JoinWorldWay {
    match manifest {
        Some(m) if !explicit_download && streaming.trim() != "off" => {
            JoinWorldWay::Stream(m.to_owned())
        }
        _ => JoinWorldWay::Download,
    }
}

/// An installed world package (from the app's world list).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    /// What `--world` takes (a path or `id@version`).
    pub spec: String,
    pub id: String,
    pub version: u64,
    pub path: Option<PathBuf>,
}

/// Whether the server's world is here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorldMatch {
    /// The server rides a test route: nothing to install.
    NotNeeded,
    /// This package is the server's.
    Installed(String),
    /// Not installed (or another build): why, and where it could be
    /// downloaded from (the join info's manifest URL), if anywhere.
    Missing {
        why: String,
        download: Option<String>,
    },
}

/// The same world by its manifest id, in full or by its last part
/// (`europe/liechtenstein` ~ `liechtenstein`): a join info may name the
/// short id (an older server) or the full one (the deploy server,
/// `europe/spain/tenerife`), and a package may have either; the SHA-256
/// check then tells the builds apart.
fn same_id(installed: &str, wanted: &str) -> bool {
    let last = |id: &str| id.rsplit('/').next().unwrap_or(id).to_owned();
    installed == wanted || last(installed) == last(wanted)
}

/// Finds the server's world among `installed` like the kiosk does: a
/// package of the same id whose SHA-256 (`sha_of`, the app hashes the
/// file) is the server's; without a SHA-256 in the join info the same id
/// and version. A package of that id and version with another SHA-256 is
/// another build (its road graph would differ).
pub fn match_world(
    info: &JoinInfo,
    installed: &[Installed],
    sha_of: &mut dyn FnMut(&Path) -> Option<String>,
) -> WorldMatch {
    let Some(id) = &info.world else {
        return WorldMatch::NotNeeded;
    };
    let spec = info.world_spec().unwrap_or_else(|| id.clone());
    let same: Vec<&Installed> = installed.iter().filter(|i| same_id(&i.id, id)).collect();
    let version_ok = |i: &Installed| info.world_version.is_none_or(|v| i.version == v);
    let mut other_build = false;
    if let Some(sha) = &info.world_sha256 {
        for i in &same {
            if let Some(p) = &i.path
                && let Some(got) = sha_of(p)
            {
                if &got == sha {
                    return WorldMatch::Installed(i.spec.clone());
                }
                other_build |= version_ok(i);
            }
        }
    } else if let Some(i) = same.iter().find(|i| version_ok(i)) {
        return WorldMatch::Installed(i.spec.clone());
    }
    let have: Vec<String> = same
        .iter()
        .map(|i| format!("{}@{}", i.id, i.version))
        .collect();
    let why = if other_build {
        format!(
            "the public server rides {spec}, and the package of that version here is another build (its SHA-256 differs)"
        )
    } else if have.is_empty() {
        format!("the public server rides the world {spec}, which is not installed here")
    } else {
        format!(
            "the public server rides {spec}; installed here: {}",
            have.join(", ")
        )
    };
    WorldMatch::Missing {
        why,
        download: info.world_manifest.clone(),
    }
}

/// What to do when the world is missing and there is nowhere to download
/// it from (the public server names no download source yet).
/// `worlds.download_on_join` (spec 4.7.1 *Download on join*).
pub const DOWNLOAD_ON_JOIN: &str = "worlds.download_on_join";
/// `worlds.ask_above_mb`.
pub const ASK_ABOVE_MB: &str = "worlds.ask_above_mb";

/// What a join does when its world is missing and the server names a
/// download for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JoinDownload {
    /// Shows what is missing; the rider installs or downloads it.
    Off,
    /// Downloads by itself, asking first above this many bytes (0:
    /// always asks).
    Auto { ask_above: u64 },
}

/// The setting's choice for a download from `manifest_url`: `auto`
/// downloads (asking above `ask_above_mb`), from a site that is not one
/// of the pinned hosts (`pinned`) it always asks; `ask` always asks;
/// `off` never downloads.
pub fn join_download(mode: &str, ask_above_mb: u64, pinned: bool) -> JoinDownload {
    match mode {
        "off" => JoinDownload::Off,
        "ask" => JoinDownload::Auto { ask_above: 0 },
        _ if !pinned => JoinDownload::Auto { ask_above: 0 },
        _ => JoinDownload::Auto {
            ask_above: ask_above_mb.saturating_mul(1_000_000),
        },
    }
}

pub fn install_hint(spec: &str) -> String {
    format!(
        "install the package {spec} (it comes with the release zips and the browser preview's worlds; World -> Change world lists those found, or ocw-desktop --fetch-world MANIFEST-URL) and join again"
    )
}

/// The URL `net check` probes for the voice server's signalling: LiveKit's
/// `/rtc/validate` under the voice URL (`wss://HOST` → `https://HOST/rtc/validate`;
/// it answers 401 without a token). Not the voice URL's root: on the public
/// server that is the project's home page since spec 9.2 H1, which would
/// answer even with LiveKit down.
pub fn voice_probe_url(voice: &str) -> String {
    let base = voice
        .replacen("wss://", "https://", 1)
        .replacen("ws://", "http://", 1);
    let base = base
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .trim_end_matches('/');
    format!("{base}/rtc/validate")
}

#[cfg(test)]
mod tests {

    /// Spec 4.7.5 *E4c – built* (W7): a join info naming the earth root's
    /// version and hash (optional until the server's E4d) rides that
    /// version's file in `versions/` from the start place; the hash alone
    /// rides the folder's root, the app finding the version by it; a join
    /// info without them (today's per-region grid) names no earth.
    #[test]
    fn a_join_info_naming_the_earth_root_pins_its_version() {
        let sha = "ab".repeat(32);
        let base = r#""join": "ocw://203.0.113.7?cert=ab", "start": {"lat": 47.14, "lon": 9.52, "name": "Vaduz"}"#;
        let i = JoinInfo::parse(&format!(
            r#"{{{base}, "earth_version": "2026.12.21.3", "earth_root_sha256": "{sha}"}}"#
        ))
        .unwrap();
        assert_eq!(i.earth_version.as_deref(), Some("2026.12.21.3"));
        assert_eq!(i.earth_pin().map(|h| h.to_string()), Some(sha.clone()));
        let url = i
            .earth_root_url("https://ocw-test.example.org/join.json")
            .unwrap();
        assert_eq!(
            url,
            "https://ocw-test.example.org/worlds/earth/versions/2026.12.21.3.json#47.140000,9.520000"
        );
        let src = ocw_worldstore::stream::grid::source_of(&url).unwrap();
        assert_eq!(
            src.kind,
            ocw_worldstore::stream::grid::IndexKind::EarthVersion
        );
        assert_eq!(src.start, Some((47.14, 9.52)));
        // The hash alone, at the site the server names.
        let j = JoinInfo::parse(&format!(
            r#"{{{base}, "earth_root_sha256": "{sha}", "earth_root": "https://files.example.org/e/root.json"}}"#
        ))
        .unwrap();
        assert_eq!(
            j.earth_root_url("https://ocw-test.example.org/join.json")
                .as_deref(),
            Some("https://files.example.org/e/root.json#47.140000,9.520000")
        );
        // Bad values are not taken; nothing named: no earth.
        let k = JoinInfo::parse(&format!(
            r#"{{{base}, "earth_version": "../x", "earth_root_sha256": "xyz", "earth_root": "ftp://x/root.json"}}"#
        ))
        .unwrap();
        assert_eq!(
            (k.earth_version, k.earth_root_sha256, k.earth_root),
            (None, None, None)
        );
        let l = JoinInfo::parse(&format!(
            r#"{{{base}, "world": "grid/32n", "world_grid_version": "v1"}}"#
        ))
        .unwrap();
        assert_eq!(l.earth_root_url("https://h.example.org/join.json"), None);
        assert!(l.grid_root_url("https://h.example.org/join.json").is_some());
    }

    use super::*;

    /// Spec 9.2 H1: the voice check probes LiveKit's path, not the home page.
    #[test]
    fn voice_probe_is_livekits_validate_path() {
        assert_eq!(
            voice_probe_url(PUBLIC_VOICE),
            "https://ocw.newk.it/rtc/validate"
        );
        assert_eq!(
            voice_probe_url("ws://192.0.2.10:7880/"),
            "http://192.0.2.10:7880/rtc/validate"
        );
        assert_eq!(
            voice_probe_url("wss://voice.example.org/lk?x=1"),
            "https://voice.example.org/lk/rtc/validate"
        );
    }

    const FP: &str = "0ae1fb51a5eacb8fb1beb577b107b5fa5f7b177f89ccd4cae299c8e23a86ff77";
    const SHA: &str = "e5b3f612aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaafbf8";

    fn short_id_info() -> String {
        format!(
            r#"{{"webtransport": "https://203.0.113.7:47801", "cert_hashes": ["{FP}"],
                "voice": "wss://ride.example.org", "world": "liechtenstein",
                "world_version": 10, "world_sha256": "{SHA}",
                "join": "ocw://203.0.113.7?cert={FP}&world=liechtenstein@10"}}"#
        )
    }

    /// The default, a changed URL and the setting cleared.
    #[test]
    fn the_setting_resolves_to_the_public_server_or_none() {
        assert_eq!(
            resolve("default").unwrap().as_deref(),
            Some(PUBLIC_JOIN_INFO)
        );
        assert_eq!(resolve("").unwrap().as_deref(), Some(PUBLIC_JOIN_INFO));
        assert_eq!(resolve(" Off ").unwrap(), None);
        assert_eq!(resolve("none").unwrap(), None);
        assert_eq!(
            resolve("https://ride.example.org/join.json")
                .unwrap()
                .as_deref(),
            Some("https://ride.example.org/join.json")
        );
        // A local test server's join info (`ocw-server --join-http`).
        assert_eq!(
            resolve("http://127.0.0.1:8080/join.json")
                .unwrap()
                .as_deref(),
            Some("http://127.0.0.1:8080/join.json")
        );
        for bad in [
            "http://ride.example.org/join.json",
            "ride.example.org",
            "https://",
            "https://a b",
        ] {
            assert!(resolve(bad).is_err(), "{bad}");
            assert_eq!(resolve_or_default(bad).as_deref(), Some(PUBLIC_JOIN_INFO));
        }
        assert_eq!(host_of(PUBLIC_JOIN_INFO), "ocw.newk.it");
        assert_eq!(label(PUBLIC_JOIN_INFO), "Public server (ocw.newk.it)");
        assert_eq!(host_of(PUBLIC_VOICE), "ocw.newk.it");
    }

    /// The default is the deploy server (11.6 Q1 (b)): the apps
    /// fetch it on the standard HTTPS port 443 (no port in the URL); people
    /// see the host alone.
    #[test]
    fn the_default_is_the_deploy_server_on_the_standard_port() {
        // The old issuer, saved by an older app, is migrated; any other
        // issuer stays as it is (the exact compare then still refuses it).
        assert_eq!(
            migrate_issuer("https://ocw.newk.it:44433/id"),
            PUBLIC_ACCOUNT_SERVER
        );
        assert_eq!(
            migrate_issuer("https://ocw-test.newk.it:44433/id/"),
            "https://ocw-test.newk.it/id/"
        );
        assert_eq!(
            migrate_issuer("https://evil.example:44433/id"),
            "https://evil.example:44433/id"
        );
        assert_eq!(
            migrate_issuer("https://ocw.newk.it:44433/other"),
            "https://ocw.newk.it:44433/other"
        );
        assert_eq!(
            legacy_issuer(PUBLIC_ACCOUNT_SERVER).as_deref(),
            Some("https://ocw.newk.it:44433/id")
        );
        assert_eq!(
            resolve_account("https://ocw.newk.it:44433/id/"),
            Ok(Some(PUBLIC_ACCOUNT_SERVER.to_owned()))
        );
        // A saved setting or an old join info with the old port 44433 works.
        assert_eq!(
            resolve("https://ocw.newk.it:44433/join.json"),
            Ok(Some(PUBLIC_JOIN_INFO.to_owned()))
        );
        let old = JoinInfo::parse(
            r#"{"webtransport": "https://203.0.113.9:47801", "cert_hashes": ["aa"],
                "voice": "wss://ocw.newk.it:44433",
                "world_manifest": "https://ocw-files.newk.it:44433/worlds/x/1/manifest.json"}"#,
        );
        if let Ok(i) = old {
            assert_eq!(i.voice.as_deref(), Some(PUBLIC_VOICE));
            assert_eq!(
                i.world_manifest.as_deref(),
                Some("https://ocw-files.newk.it/worlds/x/1/manifest.json")
            );
        }
        assert_eq!(PUBLIC_JOIN_INFO, "https://ocw.newk.it/join.json");
        assert_eq!(PUBLIC_VOICE, "wss://ocw.newk.it");
        assert!(valid_url(PUBLIC_JOIN_INFO));
        assert_eq!(
            resolve("https://ocw.newk.it/join.json").unwrap().as_deref(),
            Some(PUBLIC_JOIN_INFO)
        );
        assert_eq!(resolve_or_default("").as_deref(), Some(PUBLIC_JOIN_INFO));
        for (url, host) in [
            ("https://ocw.newk.it/join.json", "ocw.newk.it"),
            ("https://ride.example.org/join.json", "ride.example.org"),
            ("https://ride.example.org:8443", "ride.example.org"),
            ("wss://ocw.newk.it", "ocw.newk.it"),
            ("https://[2001:db8::7]/join.json", "[2001:db8::7]"),
            ("https://[2001:db8::7]/join.json", "[2001:db8::7]"),
            ("ocw.newk.it:x", "ocw.newk.it:x"),
        ] {
            assert_eq!(host_of(url), host, "{url}");
        }
    }

    /// A route name with `&`, `#`, `+`, `%` and umlauts (a hosted ride's
    /// uploaded GPX, 2026-12-16): %-encoded once in the web join link and
    /// decoded once by the link parser – the query is not split, the
    /// fragment not cut, `+` not turned into a space. The server's marker
    /// that the route is its own rides along.
    #[test]
    fn a_route_name_with_query_characters_survives_the_join_link() {
        let name = "A & B #2 + 50% – Ü";
        let json = format!(
            r#"{{"webtransport": "https://203.0.113.7:47801", "cert_hashes": ["{FP}"],
                "world": "grid/32n", "world_version": 3, "route": "{name}",
                "route_from_server": true}}"#
        );
        let i = JoinInfo::parse(&json).unwrap();
        assert_eq!(i.route.as_deref(), Some(name));
        assert!(i.route_from_server);
        assert!(!i.link.contains(' ') && !i.link.contains('#'), "{}", i.link);
        let link = ocw_protocol::join::JoinLink::parse(&i.link).unwrap();
        assert_eq!(link.route.as_deref(), Some(name));
        assert_eq!(link.world.as_deref(), Some("grid/32n@3"));
        assert_eq!(link.cert.as_deref(), Some(FP));
        assert!(link.route_from_server);
        // The link written again reads the same (encoded once).
        let again = ocw_protocol::join::JoinLink::parse(&link.to_link()).unwrap();
        assert_eq!(again, link);
        // An older server: no marker.
        let old =
            JoinInfo::parse(&json.replace(r#""route_from_server": true"#, r#""x": 1"#)).unwrap();
        assert!(!old.route_from_server);
        assert!(
            !ocw_protocol::join::JoinLink::parse(&old.link)
                .unwrap()
                .route_from_server
        );
    }

    /// The deploy server's join info as it serves it (2026-11-29: Tenerife,
    /// a named route with spaces, the full manifest id, voice on 443).
    #[test]
    fn the_deploy_servers_join_info_gives_its_link_world_and_voice() {
        let json = format!(
            r#"{{"webtransport": "https://203.0.113.9:47801", "cert_hashes": ["{FP}"],
                "not_after_unix_s": 1765000000, "voice": "wss://ocw.newk.it",
                "world": "europe/spain/tenerife", "world_version": 18,
                "world_sha256": "{SHA}", "route": "Puerto de la Cruz - Teide",
                "query": "server=https%3A%2F%2F203.0.113.9%3A47801&cert-hash={FP}",
                "join": "ocw://203.0.113.9?cert={FP}&world=europe/spain/tenerife@18&route=Puerto%20de%20la%20Cruz%20-%20Teide"}}"#
        );
        let i = JoinInfo::parse(&json).unwrap();
        assert_eq!(i.voice.as_deref(), Some(PUBLIC_VOICE));
        assert_eq!(i.world_spec().as_deref(), Some("europe/spain/tenerife@18"));
        let link = ocw_protocol::join::JoinLink::parse(&i.link).unwrap();
        assert_eq!(link.port, 47800, "the game on UDP 47800");
        assert_eq!(link.route.as_deref(), Some("Puerto de la Cruz - Teide"));
        // Found by its SHA-256 under either id form.
        for id in ["europe/spain/tenerife", "tenerife"] {
            let here = [pkg(id, 18, "/w/tenerife.ocwpkg")];
            assert_eq!(
                match_world(&i, &here, &mut |_| Some(SHA.to_string())),
                WorldMatch::Installed(format!("{id}@18"))
            );
        }
        // Not installed: the "install this world" message.
        let here = [pkg("liechtenstein", 14, "/w/li.ocwpkg")];
        let m = match_world(&i, &here, &mut |_| None);
        let WorldMatch::Missing {
            why,
            download: None,
        } = m
        else {
            panic!("{m:?}")
        };
        assert_eq!(
            why,
            "the public server rides the world europe/spain/tenerife@18, which is not installed here"
        );
        assert!(
            install_hint("europe/spain/tenerife@18")
                .contains("install the package europe/spain/tenerife@18")
        );
    }

    /// The deploy server names no `world_manifest` and the files site had
    /// no catalogue (2026-12-06: a desktop without Tenerife could not join
    /// the public server): the world's manifest on the public mirror by its
    /// full id and version, only with the SHA-256 to check it against.
    #[test]
    fn the_mirror_names_the_servers_world_by_id_and_version() {
        let json = format!(
            r#"{{"webtransport": "https://203.0.113.9:47801", "cert_hashes": ["{FP}"],
                "world": "europe/spain/tenerife", "world_version": 18, "world_sha256": "{SHA}"}}"#
        );
        let i = JoinInfo::parse(&json).unwrap();
        assert_eq!(
            i.mirror_manifest(PUBLIC_WORLD_MIRROR).as_deref(),
            Some("https://newkit.github.io/OCW/worlds/europe/spain/tenerife/18/manifest.json")
        );
        assert_eq!(
            i.mirror_manifest("http://127.0.0.1:9/w").as_deref(),
            Some("http://127.0.0.1:9/w/europe/spain/tenerife/18/manifest.json")
        );
        assert_eq!(i.mirror_manifest(""), None, "no mirror");
        for broken in [
            JoinInfo {
                world_version: None,
                ..i.clone()
            },
            JoinInfo {
                world_sha256: None,
                ..i.clone()
            },
            JoinInfo {
                world: Some("tenerife".into()),
                ..i.clone()
            },
            JoinInfo {
                world: Some("europe/../etc".into()),
                ..i.clone()
            },
            JoinInfo {
                world: None,
                ..i.clone()
            },
        ] {
            assert_eq!(
                broken.mirror_manifest(PUBLIC_WORLD_MIRROR),
                None,
                "{broken:?}"
            );
        }
    }

    /// The registry's default is the built-in server; the setting's
    /// values are checked when they are set.
    #[test]
    fn the_registry_has_the_setting() {
        let d = crate::settings::def(SETTING).expect("registered");
        assert_eq!(d.default, "default");
        assert_eq!(
            resolve(d.default).unwrap().as_deref(),
            Some(PUBLIC_JOIN_INFO)
        );
        assert!(d.parse("off").is_ok());
        assert!(d.parse("https://ride.example.org/join.json").is_ok());
        assert!(d.parse("ride.example.org").is_err());
        // The browser takes its server from the page (config.json).
        assert!(!crate::settings::applies(
            SETTING,
            crate::menu::model::Platform::Browser
        ));
    }

    #[test]
    fn the_join_info_gives_the_desktop_link_and_the_world() {
        let i = JoinInfo::parse(&short_id_info()).unwrap();
        assert_eq!(
            i.link,
            format!("ocw://203.0.113.7?cert={FP}&world=liechtenstein@10")
        );
        assert_eq!(i.world_spec().as_deref(), Some("liechtenstein@10"));
        assert_eq!(i.world_sha256.as_deref(), Some(SHA));
        assert_eq!(i.voice.as_deref(), Some("wss://ride.example.org"));
        assert_eq!(i.world_manifest, None);
        assert!(ocw_protocol::join::JoinLink::parse(&i.link).is_ok());
        // Without `join`: the WebTransport URL with the hash.
        let old = short_id_info().replace("\"join\"", "\"old_join\"");
        let i = JoinInfo::parse(&old).unwrap();
        assert_eq!(
            i.link,
            format!("https://203.0.113.7:47801?cert-hash={FP}&world=liechtenstein@10")
        );
        // A test route.
        let i = JoinInfo::parse(&format!(
            r#"{{"webtransport": "https://203.0.113.7:47801", "cert_hashes": ["{FP}"], "route": "loop"}}"#
        ))
        .unwrap();
        assert_eq!(i.world, None);
        assert!(i.link.ends_with("&route=loop"), "{}", i.link);
        // The browsers' way in, for a rejoin (spec 6.2 *Rejoin*).
        assert_eq!(i.webtransport.as_deref(), Some("https://203.0.113.7:47801"));
        assert_eq!(i.cert_hashes, [FP]);
        // Refused: not JSON, no link, a link with quotes or spaces.
        for bad in [
            "[1]".to_string(),
            "{".into(),
            r#"{"world": "liechtenstein"}"#.into(),
            format!(r#"{{"join": "ocw://h?cert={FP}\" --exec x"}}"#),
            format!(r#"{{"webtransport": "https://h:1/x", "cert_hashes": ["{FP}"]}}"#),
        ] {
            assert!(JoinInfo::parse(&bad).is_err(), "{bad}");
        }
        // A bad world id is dropped, not used.
        let i =
            JoinInfo::parse(&short_id_info().replace("\"liechtenstein\"", "\"../x y\"")).unwrap();
        assert_eq!(i.world, None);
    }

    /// Spec 4.7.4 *The join of a grid world*: a server riding a grid
    /// names it `grid/<zone>` with `world_grid_version` and the root's
    /// SHA-256, no manifest (the test server's join info of 2026-12-13);
    /// the grid's root is on the join info's own site, with the zone.
    #[test]
    fn a_grid_worlds_join_info_names_its_root_on_the_same_site() {
        let json = format!(
            r#"{{"webtransport": "https://203.0.113.7:47811", "cert_hashes": ["{FP}"],
                "world": "grid/32n", "world_sha256": "{SHA}",
                "world_grid_version": "blackforest-north-2pass",
                "join": "ocw://203.0.113.7:47810?cert={FP}&world=grid/32n"}}"#
        );
        let i = JoinInfo::parse(&json).unwrap();
        assert_eq!(i.world.as_deref(), Some("grid/32n"));
        assert_eq!(
            i.world_grid_version.as_deref(),
            Some("blackforest-north-2pass")
        );
        assert_eq!(i.world_manifest, None);
        assert_eq!(
            i.grid_root_url("https://ocw-test.example.org/join.json")
                .as_deref(),
            Some("https://ocw-test.example.org/worlds/grid/blackforest-north-2pass/root.json#32N")
        );
        assert_eq!(
            i.world_spec().as_deref(),
            Some("grid/32n, version blackforest-north-2pass")
        );
        // With the server's `world_manifest` naming the root (the stop-gap
        // of 2026-12-13): that URL, with the zone.
        let with = JoinInfo::parse(&json.replace(
            "\"world_grid_version\"",
            "\"world_manifest\": \"https://files.example.org/worlds/grid/blackforest-north-2pass/root.json\", \"world_grid_version\"",
        ))
        .unwrap();
        assert_eq!(
            with.grid_root_url("https://other.example.org/join.json")
                .as_deref(),
            Some("https://files.example.org/worlds/grid/blackforest-north-2pass/root.json#32N")
        );
        // A package's join info has no grid; a bad version is dropped.
        assert_eq!(
            JoinInfo::parse(&short_id_info())
                .unwrap()
                .grid_root_url("https://h/j"),
            None
        );
        let bad = JoinInfo::parse(&json.replace("blackforest-north-2pass", "../x")).unwrap();
        assert_eq!(bad.world_grid_version, None);
        assert_eq!(grid_zone("grid/33s").as_deref(), Some("33S"));
        assert_eq!(
            grid_zone("grid/32n/black-forest-north").as_deref(),
            Some("32N")
        );
        assert_eq!(grid_zone("local/grid-32n"), None);
        assert_eq!(grid_zone("grid/"), None);
        assert_eq!(grid_zone("europe/liechtenstein"), None);
        assert_eq!(grid_root_url("file:///x", "v1", None), None);
        assert_eq!(
            grid_root_url("http://127.0.0.1:9/join.json?room=a", "v1", None).as_deref(),
            Some("http://127.0.0.1:9/worlds/grid/v1/root.json")
        );
    }

    /// Spec 4.7.1 W1 / 4.7.4 Q4 (a): the join info's `world_manifest`
    /// (`ocw-server --world-manifest-url`) and every room's own, as the
    /// server writes them; a room's join takes its room's manifest, the
    /// main room the top one; bad values are dropped.
    /// Spec 4.7.5 E6: the join info and its rooms name their start as a
    /// place; values off the globe or names with control characters are
    /// dropped.
    #[test]
    fn the_join_info_names_its_start_place() {
        let json = short_id_info().replace(
            "\"voice\"",
            r#""start": {"lat": 47.141, "lon": 9.521, "name": " Vaduz "},
               "rooms": [
                 {"id": "a", "start": {"lat": 47.2, "lon": 9.5}},
                 {"id": "b", "start": {"lat": 95.0, "lon": 9.5, "name": "Nowhere"}},
                 {"id": "c", "start": {"lat": 47.0, "lon": 9.0, "name": "bad\u0007"}}
               ],
               "voice""#,
        );
        let i = JoinInfo::parse(&json).unwrap();
        let s = i.start.clone().unwrap();
        assert_eq!(s.name.as_deref(), Some("Vaduz"));
        assert_eq!(s.label(), "Vaduz (47.1410 N, 9.5210 E)");
        assert_eq!(
            i.rooms[0].start.as_ref().unwrap().label(),
            "47.2000 N, 9.5000 E"
        );
        assert_eq!(i.rooms[1].start, None);
        assert_eq!(i.rooms[2].start.as_ref().unwrap().name, None);
    }

    #[test]
    fn the_join_info_names_the_world_manifest_and_each_rooms() {
        let top = "https://files.example.org/ride/worlds/liechtenstein/10/manifest.json";
        let andorra = "https://files.example.org/ride/worlds/andorra/27/manifest.json";
        let json = short_id_info().replace(
            "\"voice\"",
            &format!(
                r#""world_manifest": "{top}",
                   "rooms": [
                     {{"id": "main", "world": "liechtenstein", "world_version": 10,
                       "world_manifest": "{top}"}},
                     {{"id": "andorra-climb", "world": "andorra", "world_version": 27,
                       "world_manifest": "{andorra}", "route": "Coll de Ordino"}},
                     {{"id": "no-manifest", "world": "tenerife"}},
                     {{"id": "bad id!", "world_manifest": "{andorra}"}},
                     {{"id": "evil", "world_manifest": "http://203.0.113.9/m.json"}}
                   ],
                   "voice""#
            ),
        );
        let i = JoinInfo::parse(&json).unwrap();
        assert_eq!(i.world_manifest.as_deref(), Some(top));
        assert_eq!(i.start, None, "an older server names no start");
        let ids: Vec<&str> = i.rooms.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["main", "andorra-climb", "no-manifest", "evil"]);
        assert_eq!(i.rooms[1].world.as_deref(), Some("andorra"));
        assert_eq!(i.rooms[1].world_version, Some(27));
        assert_eq!(i.manifest_for(None).as_deref(), Some(top));
        assert_eq!(i.manifest_for(Some("main")).as_deref(), Some(top));
        assert_eq!(
            i.manifest_for(Some("andorra-climb")).as_deref(),
            Some(andorra)
        );
        assert_eq!(i.manifest_for(Some("no-manifest")), None);
        // http:// only on this computer.
        assert_eq!(i.manifest_for(Some("evil")), None);
        // A room the list does not name: the join info's own (the answer of
        // `/join.json?room=ID` names the room's world at the top).
        assert_eq!(i.manifest_for(Some("elsewhere")).as_deref(), Some(top));
        // A local test site's manifest is taken.
        let local = short_id_info().replace(
            "\"voice\"",
            r#""world_manifest": "http://127.0.0.1:8123/w/li/10/manifest.json", "voice""#,
        );
        assert_eq!(
            JoinInfo::parse(&local).unwrap().world_manifest.as_deref(),
            Some("http://127.0.0.1:8123/w/li/10/manifest.json")
        );
        for bad in [
            "http://files.example.org/m.json",
            "ftp://127.0.0.1/m.json",
            "https://h/m.json\" x",
            "http://127.0.0.1.example.org/m.json",
        ] {
            assert!(!valid_manifest_url(bad), "{bad}");
        }
    }

    /// Spec 4.7.4 Q4 (a): streaming on (the default) streams a missing
    /// world from its manifest; off, without a manifest, or the rider's
    /// *Download the world and join* downloads it whole.
    #[test]
    fn a_missing_world_streams_or_downloads_by_the_setting() {
        let m = "https://files.example.org/w/li/10/manifest.json";
        assert_eq!(
            join_world_way("on", Some(m), false),
            JoinWorldWay::Stream(m.into())
        );
        assert_eq!(
            join_world_way("off", Some(m), false),
            JoinWorldWay::Download
        );
        assert_eq!(join_world_way("on", None, false), JoinWorldWay::Download);
        assert_eq!(join_world_way("on", Some(m), true), JoinWorldWay::Download);
        let def = crate::settings::SETTINGS
            .iter()
            .find(|d| d.key == STREAMING)
            .expect("worlds.streaming is a setting");
        assert_eq!(def.default, "on");
    }

    fn pkg(id: &str, version: u64, path: &str) -> Installed {
        Installed {
            spec: format!("{id}@{version}"),
            id: id.into(),
            version,
            path: Some(PathBuf::from(path)),
        }
    }

    #[test]
    fn the_world_is_found_by_sha256_else_by_id_and_version() {
        let info = JoinInfo::parse(&short_id_info()).unwrap();
        let installed = [
            pkg("europe/liechtenstein", 9, "/w/old.ocwpkg"),
            pkg("europe/liechtenstein", 10, "/w/li.ocwpkg"),
            pkg("blackforest", 3, "/w/bf.ocwpkg"),
        ];
        let mut hashed = Vec::new();
        let mut sha = |p: &Path| {
            hashed.push(p.to_path_buf());
            Some(if p.ends_with("li.ocwpkg") {
                SHA.to_string()
            } else {
                "0".repeat(64)
            })
        };
        assert_eq!(
            match_world(&info, &installed, &mut sha),
            WorldMatch::Installed("europe/liechtenstein@10".into())
        );
        // Only packages of the server's id are hashed.
        assert!(
            !hashed.iter().any(|p| p.ends_with("bf.ocwpkg")),
            "{hashed:?}"
        );
        // Another build of the same version.
        let m = match_world(&info, &installed, &mut |_| Some("1".repeat(64)));
        let WorldMatch::Missing {
            why,
            download: None,
        } = m
        else {
            panic!("{m:?}")
        };
        assert!(why.contains("another build"), "{why}");
        // Not installed at all: said so; no download source.
        let m = match_world(&info, &installed[2..], &mut |_| None);
        assert_eq!(
            m,
            WorldMatch::Missing {
                why: "the public server rides the world liechtenstein@10, which is not installed here".into(),
                download: None
            }
        );
        // Without a SHA-256: id and version.
        let mut no_sha = info.clone();
        no_sha.world_sha256 = None;
        assert_eq!(
            match_world(&no_sha, &installed, &mut |_| panic!("no hashing")),
            WorldMatch::Installed("europe/liechtenstein@10".into())
        );
        let m = match_world(&no_sha, &installed[..1], &mut |_| None);
        let WorldMatch::Missing { why, .. } = m else {
            panic!()
        };
        assert!(
            why.contains("installed here: europe/liechtenstein@9"),
            "{why}"
        );
        // A download source named by the server.
        let mut src = info.clone();
        src.world_manifest =
            Some("https://worlds.example.org/liechtenstein/10/manifest.json".into());
        let m = match_world(&src, &[], &mut |_| None);
        assert!(
            matches!(
                m,
                WorldMatch::Missing {
                    download: Some(_),
                    ..
                }
            ),
            "{m:?}"
        );
        // A test route needs nothing.
        let mut route = info;
        route.world = None;
        assert_eq!(
            match_world(&route, &[], &mut |_| None),
            WorldMatch::NotNeeded
        );
        assert!(install_hint("liechtenstein@10").contains("liechtenstein@10"));
    }

    /// The accounts server (9.2 H3): the default, another one, off, and
    /// what is refused.
    /// Spec 4.7.1 *Download on join*: auto downloads the 40 MB world
    /// at once, asks before the 300 MB one (over 250 MB) and before any
    /// from a site that is not pinned; ask always asks; off never.
    #[test]
    fn download_on_join_follows_the_setting_and_the_size() {
        let mb = 1_000_000;
        let auto = join_download("auto", 250, true);
        assert_eq!(
            auto,
            JoinDownload::Auto {
                ask_above: 250 * mb
            }
        );
        let JoinDownload::Auto { ask_above } = auto else {
            unreachable!()
        };
        assert!(40 * mb <= ask_above, "Fictional Valley (40 MB) downloads");
        assert!(300 * mb > ask_above, "Fictional Ridge (300 MB) asks");
        assert_eq!(
            join_download("auto", 250, false),
            JoinDownload::Auto { ask_above: 0 }
        );
        assert_eq!(
            join_download("ask", 250, true),
            JoinDownload::Auto { ask_above: 0 }
        );
        assert_eq!(join_download("off", 250, true), JoinDownload::Off);
    }

    #[test]
    fn the_account_setting_resolves_to_the_public_accounts_server_or_none() {
        assert_eq!(PUBLIC_ACCOUNT_SERVER, "https://ocw.newk.it/id");
        assert_eq!(host_of(PUBLIC_ACCOUNT_SERVER), host_of(PUBLIC_JOIN_INFO));
        assert!(valid_account_url(PUBLIC_ACCOUNT_SERVER));
        for v in ["default", "", " Default ", "https://ocw.newk.it/id/"] {
            assert_eq!(
                resolve_account(v).unwrap().as_deref(),
                Some(PUBLIC_ACCOUNT_SERVER),
                "{v:?}"
            );
        }
        assert_eq!(resolve_account("off").unwrap(), None);
        assert_eq!(resolve_account("NONE").unwrap(), None);
        assert_eq!(
            resolve_account("https://accounts.example.org/")
                .unwrap()
                .as_deref(),
            Some("https://accounts.example.org")
        );
        // The development backend on this machine.
        assert_eq!(
            resolve_account("http://127.0.0.1:8480").unwrap().as_deref(),
            Some("http://127.0.0.1:8480")
        );
        assert!(resolve_account("http://localhost:8480").is_ok());
        for bad in [
            "http://accounts.example.org",
            "http://127.0.0.1.evil.example",
            "accounts.example.org",
            "https://",
            "https://a b",
            "https://accounts.example.org/?x=1",
        ] {
            assert!(resolve_account(bad).is_err(), "{bad}");
            assert_eq!(
                resolve_account_or_default(bad).as_deref(),
                Some(PUBLIC_ACCOUNT_SERVER)
            );
        }
    }

    /// The scripts and pages that cannot use the constant carry the same
    /// text (the kiosks, the browser page's fallback, the preview site).
    #[test]
    fn every_copy_of_the_address_is_the_same() {
        for (file, text) in [
            (
                "scripts/ocw-kiosk.sh",
                include_str!("../../../scripts/ocw-kiosk.sh"),
            ),
            (
                "scripts/ocw-kiosk.ps1",
                include_str!("../../../scripts/ocw-kiosk.ps1"),
            ),
            (
                "scripts/kiosk.env",
                include_str!("../../../scripts/kiosk.env"),
            ),
            (
                "apps/web/web/index.html",
                include_str!("../../../apps/web/web/index.html"),
            ),
            (
                "scripts/web-preview-site.py",
                include_str!("../../../scripts/web-preview-site.py"),
            ),
        ] {
            assert!(text.contains(PUBLIC_JOIN_INFO), "{file}");
        }
        let page = include_str!("../../../apps/web/web/index.html");
        assert!(
            page.contains(&format!(
                "const OCW_PUBLIC_JOIN_INFO = \"{PUBLIC_JOIN_INFO}\";"
            )),
            "index.html's fallback"
        );
        assert!(include_str!("../../../scripts/web-preview-site.py").contains(PUBLIC_VOICE));
        // The accounts server (9.2 H3): the preview site's `signin` (the
        // deploy kit's issuer, game domain + `/id`, is tested there).
        assert!(
            include_str!("../../../scripts/web-preview-site.py")
                .contains(&format!("\"signin\": \"{PUBLIC_ACCOUNT_SERVER}\"")),
            "web-preview-site.py PUBLIC_SERVER signin"
        );
    }

    /// `server` = production or testing (spec 11.6.1): `default` names the
    /// ride server and the accounts server of the same environment; an
    /// explicit URL and `off` are unchanged; the label says Test server.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn the_selected_servers_files_host_is_trusted_for_worlds() {
        let testing = "https://ocw-test.newk.it/worlds/x/manifest.json";
        let prod = world_hosts_for(Server::Production, "");
        assert_eq!(trusted_files_host(Server::Production), None);
        assert_eq!(prod, ocw_worldstore::http::HostList::builtin());
        assert!(prod.check(testing).is_err());
        let test = world_hosts_for(Server::Testing, "");
        assert_eq!(
            trusted_files_host(Server::Testing).as_deref(),
            Some("ocw-test.newk.it")
        );
        assert!(test.check(testing).is_ok());
        // Other ports and hosts stay refused; the built-ins stay.
        assert!(test.check("https://ocw-test.newk.it:8443/x").is_err());
        assert!(test.check("https://example.org/x").is_err());
        assert!(test.check("https://ocw-files.newk.it/x").is_ok());
        assert!(
            world_hosts_for(Server::Testing, "w.example.org")
                .check("https://w.example.org/x")
                .is_ok()
        );
    }

    #[test]
    fn the_server_setting_picks_both_defaults() {
        assert_eq!(Server::parse("production"), Some(Server::Production));
        assert_eq!(Server::parse("Testing"), Some(Server::Testing));
        assert_eq!(Server::parse("test"), Some(Server::Testing));
        assert_eq!(Server::parse("staging"), None);
        assert_eq!(Server::default(), Server::Production);
        for (server, join, account) in [
            (Server::Production, PUBLIC_JOIN_INFO, PUBLIC_ACCOUNT_SERVER),
            (Server::Testing, TESTING_JOIN_INFO, TESTING_ACCOUNT_SERVER),
        ] {
            for d in ["default", "", " Default "] {
                assert_eq!(resolve_for(server, d).unwrap().as_deref(), Some(join));
                assert_eq!(
                    resolve_account_for(server, d).unwrap().as_deref(),
                    Some(account)
                );
            }
            assert_eq!(resolve_for(server, "off").unwrap(), None);
            assert_eq!(resolve_account_for(server, "none").unwrap(), None);
            assert_eq!(
                resolve_for(server, "https://other.example.org/join.json")
                    .unwrap()
                    .as_deref(),
                Some("https://other.example.org/join.json")
            );
            // Both on one host, ports in neither (the server's join info names them).
            assert_eq!(host_of(join), host_of(account));
            assert_eq!(host_of(join), host_of(server.join_info()));
        }
        assert_eq!(host_of(TESTING_JOIN_INFO), "ocw-test.newk.it");
        assert_eq!(host_of(TESTING_VOICE), "ocw-test.newk.it");
        assert!(valid_url(TESTING_JOIN_INFO) && valid_account_url(TESTING_ACCOUNT_SERVER));
        assert_eq!(label(TESTING_JOIN_INFO), "Test server (ocw-test.newk.it)");
        assert_eq!(label(PUBLIC_JOIN_INFO), "Public server (ocw.newk.it)");
        // Nothing selected in a test: production (the other tests rely on it).
        assert_eq!(selected(), Server::Production);
        assert_eq!(default_join_info(), PUBLIC_JOIN_INFO);
    }
}
