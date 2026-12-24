//! How browsers from the internet find the server (spec 11.5 *Join info*):
//! a small HTTP endpoint that answers `GET /join.json` with the server's
//! current WebTransport URL and certificate hashes (the current one and,
//! a day before a renewal, the next one), its voice URL and its world – so
//! a page (the public preview on GitHub Pages) learns the certificate at
//! runtime instead of having it baked in when it was built. Everything
//! else on the port is passed on unchanged to an upstream (the bundled
//! voice server's signalling port), so one TLS port of a hosting's proxy
//! (the deploy server's `https://HOST`, `wss://HOST`) serves both.
//!
//! The answer holds no secret: it is what a join link says. It is allowed
//! for every origin (`Access-Control-Allow-Origin: *`, no credentials) and
//! never cached (the hashes change at renewal and restart).
//!
//! **Rooms that are not open (spec 6.2 *Waiting for a ride's room*):** a
//! hosted ride's room is opened 15 min before its start; before that (and
//! after it ended) `/join.json?room=ID` answers 404 with a JSON
//! [`RoomNotice`] the hosting service publishes ([`JoinBoard::set_notices`]):
//! the ride's state and times, the server's `now` and how many pages wait
//! (`&wait=TOKEN`). An unknown room is `{"room","state":"unknown","now"}`.
//!
//! **More answers ([`ExtraRoutes`]):** a server may answer more requests
//! on the same port before they are passed on – the hosted server's status
//! page and statistics (spec 11.5 *Status page*) plug in this way. `/join.json`
//! is always answered here first.
//!
//! Passing on: the request head is read (up to [`MAX_HEAD`] bytes), then
//! the connection is joined to a new one to the upstream. A request that
//! is not a WebSocket upgrade goes with `Connection: close`, so a proxy
//! that keeps connections open never sends a later `/join.json` there.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// The path of the join info.
pub const PATH: &str = "/join.json";

/// The longest request head read before answering or passing on.
pub const MAX_HEAD: usize = 16 * 1024;

/// How long a client may take to send its request head.
const HEAD_TIMEOUT: Duration = Duration::from_secs(10);

/// What a page needs to join (the body of `/join.json`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct JoinInfo {
    /// The WebTransport URL riders from the internet use
    /// (`https://IPV4:47801`).
    pub webtransport: String,
    /// The SHA-256 hashes (hex) the page passes as
    /// `serverCertificateHashes`: the current certificate first, then the
    /// next one once it is announced (a day before the renewal).
    pub cert_hashes: Vec<String>,
    /// When the current certificate ends (Unix s).
    pub not_after_unix_s: i64,
    /// The voice server's URL for riders from the internet (`wss://…`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voice: Option<String>,
    /// The world package the session rides (its manifest id), with its
    /// version and the SHA-256 of the package file: the page must load the
    /// same package.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub world: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub world_version: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub world_sha256: Option<String>,
    /// A grid world's version label (spec 4.7.4 S-3c): the page rides the
    /// same version (its root's SHA-256 is `world_sha256`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub world_grid_version: Option<String>,
    /// The earth root the session rides (spec 4.7.5 *E4d – built*, W7):
    /// its version, the SHA-256 of its root file (`earth/versions/
    /// <version>.json`) and – when the earth folder is not the clients'
    /// default `<origin>/worlds/earth/` – its `root.json`'s URL. Every
    /// rider opens that version from `start`. Left out for any other
    /// world, as by every older server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub earth_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub earth_root_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub earth_root: Option<String>,
    /// Where a client downloads the world's signed manifest
    /// (`--world-manifest-url`, spec 4.7.1 W1); left out without the
    /// option, as by every older server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub world_manifest: Option<String>,
    /// Where the session's riders start, in the world's metres (x, z,
    /// rounded): a browser riding a grid zone loads the graph blocks
    /// around it first instead of the whole zone (spec 4.7.4 *The
    /// browser's lean grid ride*). Left out for a test route, as by every
    /// older server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub world_start: Option<[i64; 2]>,
    /// Where the session's riders start as a place on the globe (spec
    /// 4.7.5 W4, E6: join info and rooms name a start, not a world's id):
    /// degrees and its name. Left out for a test route, as by every older
    /// server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<JoinStart>,
    /// The route ridden (none: a free ride); a test route's name without a
    /// world.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub route: Option<String>,
    /// `route` is only the route's name: the server holds the route (a
    /// hosted ride's uploaded GPX, a library route) and sends it in the
    /// Welcome; clients never look it up in their package. Left out
    /// (false) by every older server.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub route_from_server: bool,
    /// The page options for joining (`server=…&cert-hash=…`).
    pub query: String,
    /// The desktop app's join link over native QUIC
    /// (`ocw://IPV4?cert=FINGERPRINT&world=ID@VERSION`; the `--listen`
    /// certificate, whose fingerprint stays the same across restarts):
    /// what a kiosk joining this server uses (`ocw-kiosk.sh`,
    /// `OCW_KIOSK_SERVER=remote`, spec 11.5 *Join info*). None without a
    /// public host.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub join: Option<String>,
    /// The room this join info is for (spec 6.2 *Rooms*,
    /// `/join.json?room=ID`): its `query` and `join` name it, its world and
    /// route are the room's. None: the server's room `main`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room: Option<String>,
    /// The riders in this room now, whether it takes no more
    /// (`--max-riders`) and whether a joining rider may start at a place
    /// of their own (`Hello.start_at`, spec 4.7.5 *A start picked in a
    /// room*). Left out when 0 / false, as by every older server.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub riders: usize,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub full: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub any_start: bool,
    /// The rooms besides `main` that run now (in the main join info only;
    /// none: the field is left out, as by every older server).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rooms: Vec<JoinRoom>,
}

/// A start place (spec 4.7.5 E6): degrees north and east, rounded to
/// 5 decimals (about a metre), and its name for people.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct JoinStart {
    pub lat: f64,
    pub lon: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

// Always finite (made by `new`): equality is total.
impl Eq for JoinStart {}

impl JoinStart {
    /// The place at (lat, lon), rounded; the name trimmed (none when
    /// empty).
    pub fn new(lat: f64, lon: f64, name: Option<String>) -> Self {
        let r = |v: f64| {
            if v.is_finite() {
                (v * 1e5).round() / 1e5
            } else {
                0.0
            }
        };
        Self {
            lat: r(lat),
            lon: r(lon),
            name: name
                .map(|n| n.trim().chars().take(80).collect::<String>())
                .filter(|n| !n.is_empty()),
        }
    }
}

/// A room of the server besides `main` (spec 6.2 *Rooms*): a hosted ride.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct JoinRoom {
    /// What a client names in its Hello and in `?room=`.
    pub id: String,
    /// What riders see.
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub world: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub world_version: Option<u64>,
    /// A grid world's version the room rides (spec 4.7.4 *The game server
    /// follows the newest world version*: each room keeps the version it
    /// opened on; its own join info names it as `world_grid_version`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub world_grid_version: Option<String>,
    /// The earth version the room rides and its root's SHA-256 (spec
    /// 4.7.5 *E4d – built*: each room pins the version it opened on; its
    /// own join info names it with `earth_root`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub earth_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub earth_root_sha256: Option<String>,
    /// The manifest URL of the room's world (see [`JoinInfo::world_manifest`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub world_manifest: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub route: Option<String>,
    /// When its ride starts (Unix s), if it has a start.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub starts_at_unix_s: Option<i64>,
    /// Where its riders start (spec 4.7.5 E6), once its world is loaded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<JoinStart>,
    /// `loading` (its world is being loaded: not open yet) or `open`.
    pub state: String,
    /// The riders in it now.
    pub riders: usize,
    /// It takes no more riders, and riders may start at a place of their
    /// own (see [`JoinInfo::full`], [`JoinInfo::any_start`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub full: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub any_start: bool,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

impl JoinInfo {
    /// Fills [`Self::query`] from the URL and hashes (and the room).
    pub fn with_query(mut self) -> Self {
        self.query =
            super::webtransport::page_query(&self.webtransport, &self.cert_hashes.join(","));
        if let Some(room) = &self.room {
            self.query.push_str("&room=");
            self.query.push_str(&query_escape(room));
        }
        self
    }
}

/// A query value with everything but unreserved characters escaped.
pub fn query_escape(v: &str) -> String {
    v.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            b => format!("%{b:02X}"),
        })
        .collect()
}

/// The value of `key` in a request target's query (`/join.json?room=a`),
/// undecoded: room ids are plain (`[a-z0-9-]`).
pub fn query_value<'a>(target: &'a str, key: &str) -> Option<&'a str> {
    let query = target.split('#').next()?.split_once('?')?.1;
    query
        .split('&')
        .find_map(|kv| kv.strip_prefix(key)?.strip_prefix('='))
}

/// What a room that is not open is (spec 6.2 *Waiting for a ride's
/// room*): a hosted ride planned on the accounts site, or one that is over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NoticeState {
    /// Scheduled: the room opens at `opens_at`.
    Planned,
    /// Ridden and over.
    Ended,
    /// Called off by its organiser.
    Cancelled,
    /// Its room did not open (`reason` says why).
    Failed,
}

/// A hosted ride's room that is not open (now): what `/join.json?room=ID`
/// tells a page that waits for it (spec 6.2 *Waiting for a ride's room*,
/// R1). Published by the hosting service with [`JoinBoard::set_notices`];
/// times in Unix ms. An open room's join info always wins over its notice.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoomNotice {
    /// The room id (`ride-<id>`).
    pub room: String,
    pub state: NoticeState,
    /// When the room opens (riders may join from then).
    pub opens_at: i64,
    /// When the ride starts.
    pub starts_at: i64,
    /// When the ride is planned to end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ends_at: Option<i64>,
    /// When it ended (ended, cancelled).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The world's name or id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub world: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<String>,
    /// The route's length (km) and climb (m).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub km: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub climb_m: Option<f64>,
    /// The event's kind (`group_ride`, `race`, `time_trial`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Why it failed (failed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The results page (URL).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub results: Option<String>,
    /// The ride as a calendar entry (URL of the `.ics`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calendar: Option<String>,
    /// The ride's page on the accounts site (URL).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<String>,
}

/// The 404 answer for a room with a notice: the notice, the server's time
/// and the pages waiting.
#[derive(Serialize)]
struct NoticeAnswer<'a> {
    #[serde(flatten)]
    notice: &'a RoomNotice,
    now: i64,
    waiting: usize,
}

/// How long a waiting page's token counts after its last poll (ms).
pub const WAIT_WINDOW_MS: i64 = 90_000;

/// The most waiting tokens kept over all rooms (the oldest go first).
pub const MAX_WAIT_TOKENS: usize = 10_000;

/// The longest waiting token (`[A-Za-z0-9_-]`).
pub const MAX_WAIT_TOKEN: usize = 32;

/// Whether `t` is a valid waiting token (1 – 32 of `[A-Za-z0-9_-]`).
pub fn valid_wait_token(t: &str) -> bool {
    (1..=MAX_WAIT_TOKEN).contains(&t.len())
        && t.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// The current join info, shared with the endpoint's thread: the main
/// room's and one per further room (spec 6.2 *Rooms*), the notices of
/// rooms that are not open and the pages waiting for them.
#[derive(Clone, Default)]
pub struct JoinBoard {
    texts: Arc<RwLock<JoinTexts>>,
    /// The tokens of the pages waiting for a room.
    waiting: Arc<Mutex<Waiters>>,
}

#[derive(Default)]
struct JoinTexts {
    main: String,
    rooms: std::collections::BTreeMap<String, String>,
    notices: HashMap<String, RoomNotice>,
}

fn pretty(info: &JoinInfo) -> String {
    serde_json::to_string_pretty(info).unwrap_or_default() + "\n"
}

/// An open room's join info (`main` for none); `None`: not open.
fn open_text(t: &JoinTexts, room: Option<&str>) -> Option<String> {
    match room {
        None | Some("") | Some(crate::MAIN_ROOM) => Some(t.main.clone()),
        Some(r) => t.rooms.get(r).cloned(),
    }
}

/// The time now (Unix ms).
fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// What `/join.json?room=…` answers with (see [`JoinBoard::answer`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JoinAnswer {
    /// The join info (200; empty: not ready, 503).
    Info(String),
    /// A room that is not open: the JSON body of the 404.
    NotOpen(String),
}

impl JoinBoard {
    fn texts(&self) -> std::sync::RwLockReadGuard<'_, JoinTexts> {
        self.texts.read().unwrap_or_else(|e| e.into_inner())
    }

    fn texts_mut(&self) -> std::sync::RwLockWriteGuard<'_, JoinTexts> {
        self.texts.write().unwrap_or_else(|e| e.into_inner())
    }

    /// Publishes `info` (later requests get it).
    pub fn set(&self, info: &JoinInfo) {
        self.texts_mut().main = pretty(info);
    }

    /// Publishes the join info of every further room (`?room=ID`); rooms
    /// left out are gone.
    pub fn set_rooms(&self, rooms: &[JoinInfo]) {
        let map = rooms
            .iter()
            .filter_map(|i| Some((i.room.clone()?, pretty(i))))
            .collect();
        self.texts_mut().rooms = map;
    }

    /// Publishes the notices of the rooms that are not open (planned,
    /// ended, cancelled, failed hosted rides; spec 6.2 *Waiting for a
    /// ride's room*), replacing all earlier ones. The hosting service calls
    /// it every minute. A room's open join info wins over its notice.
    pub fn set_notices(&self, notices: Vec<RoomNotice>) {
        let map: HashMap<_, _> = notices.into_iter().map(|n| (n.room.clone(), n)).collect();
        self.texts_mut().notices = map;
        // Tokens of rooms without a notice any more are gone.
        let t = self.texts();
        self.waiting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .keep_rooms(|room| t.notices.contains_key(room));
    }

    /// The published text (empty before the first [`Self::set`]).
    pub fn text(&self) -> String {
        self.texts().main.clone()
    }

    /// A room's text: `main` (or none) is [`Self::text`]; `None`: no such
    /// room open.
    pub fn text_for(&self, room: Option<&str>) -> Option<String> {
        open_text(&self.texts(), room)
    }

    /// The answer for `room` at `now` (Unix ms), counting `wait` (a
    /// waiting page's token, ignored unless valid and the room has a
    /// notice) as one of the room's waiting pages.
    pub fn answer(&self, room: Option<&str>, wait: Option<&str>, now: i64) -> JoinAnswer {
        let t = self.texts();
        if let Some(text) = open_text(&t, room) {
            return JoinAnswer::Info(text);
        }
        let room = room.unwrap_or_default();
        let Some(notice) = t.notices.get(room) else {
            let body = serde_json::json!({ "room": room, "state": "unknown", "now": now });
            return JoinAnswer::NotOpen(body.to_string() + "\n");
        };
        let waiting = self.count_waiting(room, wait.filter(|w| valid_wait_token(w)), now);
        let body = NoticeAnswer {
            notice,
            now,
            waiting,
        };
        JoinAnswer::NotOpen(serde_json::to_string_pretty(&body).unwrap_or_default() + "\n")
    }

    /// Notes `token` for `room` at `now` and counts the room's tokens seen
    /// in the last [`WAIT_WINDOW_MS`].
    fn count_waiting(&self, room: &str, token: Option<&str>, now: i64) -> usize {
        let mut w = self.waiting.lock().unwrap_or_else(|e| e.into_inner());
        w.expire(now);
        if let Some(token) = token {
            w.note(room, token, now);
        }
        w.per_room.get(room).copied().unwrap_or(0)
    }
}

/// The waiting pages' tokens: when each was last seen, in time order, and
/// the count per room (every poll is O(log n); at most
/// [`MAX_WAIT_TOKENS`]).
#[derive(Default)]
struct Waiters {
    /// (room, token) → last seen (Unix ms).
    seen: HashMap<(String, String), i64>,
    /// (last seen, room, token), oldest first.
    order: std::collections::BTreeSet<(i64, String, String)>,
    per_room: HashMap<String, usize>,
}

impl Waiters {
    fn len(&self) -> usize {
        self.seen.len()
    }

    fn contains(&self, room: &str, token: &str) -> bool {
        self.seen
            .contains_key(&(room.to_string(), token.to_string()))
    }

    fn remove(&mut self, room: &str, token: &str) {
        if let Some(at) = self.seen.remove(&(room.to_string(), token.to_string())) {
            self.order
                .remove(&(at, room.to_string(), token.to_string()));
            if let Some(n) = self.per_room.get_mut(room) {
                *n -= 1;
                if *n == 0 {
                    self.per_room.remove(room);
                }
            }
        }
    }

    fn pop_oldest(&mut self) {
        if let Some((_, room, token)) = self.order.first().cloned() {
            self.remove(&room, &token);
        }
    }

    /// Drops the tokens not seen in the last [`WAIT_WINDOW_MS`].
    fn expire(&mut self, now: i64) {
        while let Some((at, _, _)) = self.order.first()
            && now - *at >= WAIT_WINDOW_MS
        {
            self.pop_oldest();
        }
    }

    fn note(&mut self, room: &str, token: &str, now: i64) {
        if self.contains(room, token) {
            self.remove(room, token);
        } else if self.len() >= MAX_WAIT_TOKENS {
            self.pop_oldest();
        }
        self.seen.insert((room.to_string(), token.to_string()), now);
        self.order
            .insert((now, room.to_string(), token.to_string()));
        *self.per_room.entry(room.to_string()).or_default() += 1;
    }

    /// Keeps only the tokens of the rooms `keep` says.
    fn keep_rooms(&mut self, keep: impl Fn(&str) -> bool) {
        let gone: Vec<(String, String)> = self
            .seen
            .keys()
            .filter(|(room, _)| !keep(room))
            .cloned()
            .collect();
        for (room, token) in gone {
            self.remove(&room, &token);
        }
    }
}

/// What to do with a request head.
#[derive(Debug, PartialEq, Eq)]
pub enum Route {
    /// Answer it here with these bytes (and close).
    Answer(Vec<u8>),
    /// Pass it on, with this head (maybe with `Connection: close`).
    Pass(Vec<u8>),
}

/// More requests a server answers on the join port (before they would be
/// passed on): `method`, the `path` without query, the whole `head`.
/// `None`: not one of its requests. Answers are built with [`response`]
/// and [`response_with`].
pub trait ExtraRoutes: Send + Sync {
    fn answer(&self, method: &str, path: &str, head: &str) -> Option<Vec<u8>>;
}

/// Decides what to do with a complete request head (`head` ends with the
/// blank line); `extra`: more answers of this server ([`ExtraRoutes`]);
/// `upstream`: whether there is one to pass on to.
pub fn route(
    head: &[u8],
    board: &JoinBoard,
    extra: Option<&dyn ExtraRoutes>,
    upstream: bool,
) -> Route {
    let text = String::from_utf8_lossy(head);
    let mut parts = text.lines().next().unwrap_or_default().split_whitespace();
    let (method, target) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let path = target.split(['?', '#']).next().unwrap_or("");
    if path == PATH {
        return Route::Answer(match method {
            "GET" | "HEAD" => {
                let room = query_value(target, "room");
                match board.answer(room, query_value(target, "wait"), now_ms()) {
                    // Not open: 404 as before (older pages say "no such
                    // room"), with what the ride is as JSON.
                    JoinAnswer::NotOpen(body) => response(
                        404,
                        "Not Found",
                        "application/json",
                        body.as_bytes(),
                        method,
                    ),
                    JoinAnswer::Info(body) if body.is_empty() => response(
                        503,
                        "Service Unavailable",
                        "text/plain",
                        b"not ready\n",
                        method,
                    ),
                    JoinAnswer::Info(body) => {
                        response(200, "OK", "application/json", body.as_bytes(), method)
                    }
                }
            }
            "OPTIONS" => response(204, "No Content", "text/plain", b"", method),
            _ => response(
                405,
                "Method Not Allowed",
                "text/plain",
                b"GET only\n",
                method,
            ),
        });
    }
    if let Some(extra) = extra
        && let Some(answer) = extra.answer(method, path, &text)
    {
        return Route::Answer(answer);
    }
    if !upstream {
        return Route::Answer(response(
            404,
            "Not Found",
            "text/plain",
            b"not found\n",
            method,
        ));
    }
    Route::Pass(close_unless_upgrade(head))
}

/// Whether a request head asks for an upgrade (a WebSocket).
pub fn has_upgrade(head: &str) -> bool {
    head.lines()
        .skip(1)
        .any(|l| l.to_ascii_lowercase().starts_with("upgrade:"))
}

/// An HTTP/1.1 response with the CORS headers, never cached, closing the
/// connection.
pub fn response(code: u16, reason: &str, kind: &str, body: &[u8], method: &str) -> Vec<u8> {
    response_with(
        (code, reason),
        kind,
        body,
        method,
        "Cache-Control: no-store\r\n",
    )
}

/// [`response`] with its own caching and more headers (`extra`, each
/// line ending with `\r\n`).
pub fn response_with(
    (code, reason): (u16, &str),
    kind: &str,
    body: &[u8],
    method: &str,
    extra: &str,
) -> Vec<u8> {
    let charset = if kind.starts_with("image/") {
        ""
    } else {
        "; charset=utf-8"
    };
    let mut out = format!(
        "HTTP/1.1 {code} {reason}\r\n\
         Content-Type: {kind}{charset}\r\n\
         Content-Length: {}\r\n\
         {extra}\
         Access-Control-Allow-Origin: *\r\n\
         Access-Control-Allow-Methods: GET, HEAD, OPTIONS\r\n\
         Access-Control-Max-Age: 600\r\n\
         X-Content-Type-Options: nosniff\r\n\
         Connection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    if method != "HEAD" {
        out.extend_from_slice(body);
    }
    out
}

/// The head with `Connection: close` unless it asks for an upgrade (a
/// WebSocket).
fn close_unless_upgrade(head: &[u8]) -> Vec<u8> {
    let text = String::from_utf8_lossy(head);
    if has_upgrade(&text) {
        return head.to_vec();
    }
    let mut out = String::with_capacity(head.len() + 20);
    let mut lines = text.split("\r\n");
    out.push_str(lines.next().unwrap_or_default());
    out.push_str("\r\n");
    for l in lines.filter(|l| !l.is_empty()) {
        if !l.to_ascii_lowercase().starts_with("connection:") {
            out.push_str(l);
            out.push_str("\r\n");
        }
    }
    out.push_str("Connection: close\r\n\r\n");
    out.into_bytes()
}

/// Where a request head ends (after `\r\n\r\n`).
fn head_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4)
}

/// The running endpoint (it runs on its own thread until the process
/// ends).
pub struct JoinFront {
    local_addr: SocketAddr,
}

impl JoinFront {
    /// Listens on `addr` (TCP) on a thread of its own; `upstream`: where
    /// other requests go (the voice server's signalling port).
    pub fn spawn(
        addr: SocketAddr,
        upstream: Option<SocketAddr>,
        board: JoinBoard,
    ) -> Result<Self, String> {
        Self::spawn_with(addr, upstream, board, None)
    }

    /// [`Self::spawn`] with more answers of this server (`extra`, e.g.
    /// a hosted server's status page).
    pub fn spawn_with(
        addr: SocketAddr,
        upstream: Option<SocketAddr>,
        board: JoinBoard,
        extra: Option<Arc<dyn ExtraRoutes>>,
    ) -> Result<Self, String> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        let listener = rt
            .block_on(TcpListener::bind(addr))
            .map_err(|e| format!("cannot listen on {addr} (join info, TCP): {e}"))?;
        let local_addr = listener.local_addr().map_err(|e| e.to_string())?;
        std::thread::Builder::new()
            .name("ocw-join-http".into())
            .spawn(move || {
                rt.block_on(async move {
                    loop {
                        let Ok((conn, _)) = listener.accept().await else {
                            tokio::time::sleep(Duration::from_millis(100)).await;
                            continue;
                        };
                        let board = board.clone();
                        let extra = extra.clone();
                        tokio::spawn(async move {
                            if let Err(e) = serve(conn, upstream, &board, extra.as_deref()).await {
                                tracing::debug!(%e, "join info connection");
                            }
                        });
                    }
                });
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { local_addr })
    }

    /// The bound address.
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }
}

async fn serve(
    mut conn: TcpStream,
    upstream: Option<SocketAddr>,
    board: &JoinBoard,
    extra: Option<&dyn ExtraRoutes>,
) -> std::io::Result<()> {
    let mut buf = Vec::with_capacity(2048);
    let end = tokio::time::timeout(HEAD_TIMEOUT, async {
        let mut chunk = [0u8; 2048];
        loop {
            if let Some(end) = head_end(&buf) {
                return Ok::<_, std::io::Error>(Some(end));
            }
            if buf.len() >= MAX_HEAD {
                return Ok(None);
            }
            let n = conn.read(&mut chunk).await?;
            if n == 0 {
                return Ok(None);
            }
            buf.extend_from_slice(&chunk[..n]);
        }
    })
    .await
    .unwrap_or(Ok(None))?;
    let Some(end) = end else {
        return Ok(());
    };
    match route(&buf[..end], board, extra, upstream.is_some()) {
        Route::Answer(bytes) => {
            conn.write_all(&bytes).await?;
            conn.shutdown().await
        }
        Route::Pass(head) => {
            let Some(up) = upstream else { return Ok(()) };
            let mut next = match TcpStream::connect(up).await {
                Ok(s) => s,
                Err(_) => {
                    let bytes = response(
                        502,
                        "Bad Gateway",
                        "text/plain",
                        b"the voice server is not running\n",
                        "GET",
                    );
                    conn.write_all(&bytes).await?;
                    return conn.shutdown().await;
                }
            };
            next.write_all(&head).await?;
            next.write_all(&buf[end..]).await?;
            tokio::io::copy_bidirectional(&mut conn, &mut next)
                .await
                .map(|_| ())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info() -> JoinInfo {
        JoinInfo {
            webtransport: "https://203.0.113.7:47801".into(),
            cert_hashes: vec!["aa".repeat(32), "bb".repeat(32)],
            not_after_unix_s: 1_800_000_000,
            voice: Some("wss://ride.example.org".into()),
            world: Some("liechtenstein".into()),
            world_version: Some(10),
            world_sha256: Some("cc".repeat(32)),
            world_grid_version: None,
            earth_version: None,
            earth_root_sha256: None,
            earth_root: None,
            world_manifest: None,
            world_start: None,
            start: None,
            route: None,
            route_from_server: false,
            query: String::new(),
            join: Some(format!(
                "ocw://203.0.113.7?cert={}&world=liechtenstein@10",
                "dd".repeat(32)
            )),
            room: None,
            rooms: Vec::new(),
            riders: 0,
            full: false,
            any_start: false,
        }
        .with_query()
    }

    /// Riders, a full ride and own start places (spec 4.7.5 *A start
    /// picked in a room*): said when so, else left out as before.
    #[test]
    fn riders_full_and_start_places_are_said_only_when_so() {
        let text = |i: &JoinInfo| serde_json::to_value(i).unwrap();
        let v = text(&info());
        for k in ["riders", "full", "any_start"] {
            assert!(v.get(k).is_none(), "{k}");
        }
        let mut i = info();
        (i.riders, i.full, i.any_start) = (4, true, true);
        i.rooms = vec![JoinRoom {
            id: "tuesday".into(),
            full: true,
            any_start: true,
            ..Default::default()
        }];
        let v = text(&i);
        assert_eq!(v["riders"], 4);
        assert_eq!((&v["full"], &v["any_start"]), (&true.into(), &true.into()));
        assert_eq!(v["rooms"][0]["full"], true);
        assert_eq!(v["rooms"][0]["any_start"], true);
    }

    #[test]
    fn rooms_have_their_own_join_info() {
        let board = JoinBoard::default();
        let mut main = info();
        main.rooms = vec![JoinRoom {
            id: "sunday-ride".into(),
            title: "Sunday ride".into(),
            state: "open".into(),
            riders: 3,
            ..Default::default()
        }];
        board.set(&main);
        let mut room = info();
        room.room = Some("sunday-ride".into());
        let room = room.with_query();
        assert!(room.query.ends_with("&room=sunday-ride"), "{}", room.query);
        board.set_rooms(std::slice::from_ref(&room));
        let get = |target: &str| {
            let head = format!("GET {target} HTTP/1.1\r\nHost: x\r\n\r\n");
            match route(head.as_bytes(), &board, None, false) {
                Route::Answer(b) => String::from_utf8(b).unwrap(),
                Route::Pass(_) => panic!("passed on"),
            }
        };
        let plain = get("/join.json");
        assert!(
            plain.contains("\"rooms\"") && plain.contains("\"Sunday ride\""),
            "{plain}"
        );
        assert!(!plain.contains("\"room\":"), "the main info names no room");
        assert_eq!(get("/join.json?room=main"), plain);
        let r = get("/join.json?room=sunday-ride");
        assert!(r.contains("\"room\": \"sunday-ride\""), "{r}");
        assert!(r.contains("&room=sunday-ride"), "{r}");
        assert!(get("/join.json?room=gone").starts_with("HTTP/1.1 404"));
        // A room that ends is gone from the board.
        board.set_rooms(&[]);
        assert!(get("/join.json?x=1&room=sunday-ride").starts_with("HTTP/1.1 404"));
        // An older server's info (no rooms) leaves both fields out.
        assert!(!serde_json::to_string(&info()).unwrap().contains("room"));
        assert_eq!(query_value("/join.json?a=1&room=b#c", "room"), Some("b"));
        assert_eq!(query_value("/join.json", "room"), None);
    }

    /// `world_manifest` is in the join info and in a room's entry when
    /// set, and absent otherwise.
    /// Spec 4.7.4 *The browser's lean grid ride*: the join info names
    /// where the session starts (package metres), so a browser loads the
    /// graph blocks around it; an older page ignores it, and without it
    /// (a package world, or nothing set) it is left out.
    #[test]
    fn the_world_start_is_named_when_set() {
        let none = serde_json::to_string(&info()).unwrap();
        assert!(!none.contains("world_start"), "{none}");
        let mut i = info();
        i.world_start = Some([-12_345, 6_789]);
        let v: serde_json::Value = serde_json::to_value(&i).unwrap();
        assert_eq!(v["world_start"], serde_json::json!([-12_345, 6_789]));
    }

    /// Spec 4.7.5 E6: the join info and its rooms name their start as a
    /// place (degrees, rounded, and a name); left out when unknown.
    #[test]
    fn the_start_place_is_named_when_known() {
        let none = serde_json::to_string(&info()).unwrap();
        assert!(!none.contains("\"start\""), "{none}");
        let mut i = info();
        i.start = Some(JoinStart::new(
            47.141_234_9,
            9.521_0,
            Some(" Vaduz ".into()),
        ));
        i.rooms = vec![JoinRoom {
            id: "vaduz-morning".into(),
            start: Some(JoinStart::new(47.2, 9.5, None)),
            ..Default::default()
        }];
        let v: serde_json::Value = serde_json::to_value(&i).unwrap();
        assert_eq!(
            v["start"],
            serde_json::json!({"lat": 47.14123, "lon": 9.521, "name": "Vaduz"})
        );
        assert_eq!(
            v["rooms"][0]["start"],
            serde_json::json!({"lat": 47.2, "lon": 9.5})
        );
        assert_eq!(JoinStart::new(f64::NAN, 1.0, Some("  ".into())).name, None);
    }

    #[test]
    fn world_manifest_is_left_out_unless_set() {
        let none = serde_json::to_string(&info()).unwrap();
        assert!(!none.contains("world_manifest"), "{none}");
        let mut i = info();
        i.world_manifest =
            Some("https://files.example.org/ride/worlds/liechtenstein/10/manifest.json".into());
        i.rooms = vec![
            JoinRoom {
                id: "a".into(),
                world_manifest: Some(
                    "https://files.example.org/ride/worlds/andorra/27/manifest.json".into(),
                ),
                ..Default::default()
            },
            JoinRoom {
                id: "b".into(),
                ..Default::default()
            },
        ];
        let v: serde_json::Value = serde_json::to_value(&i).unwrap();
        assert_eq!(
            v["world_manifest"],
            "https://files.example.org/ride/worlds/liechtenstein/10/manifest.json"
        );
        assert_eq!(
            v["rooms"][0]["world_manifest"],
            "https://files.example.org/ride/worlds/andorra/27/manifest.json"
        );
        assert!(v["rooms"][1].get("world_manifest").is_none());
    }

    #[test]
    fn the_join_info_names_both_hashes_and_no_secret() {
        let i = info();
        assert_eq!(
            i.query,
            format!(
                "server=https%3A%2F%2F203.0.113.7%3A47801&cert-hash={},{}",
                "aa".repeat(32),
                "bb".repeat(32)
            )
        );
        let board = JoinBoard::default();
        board.set(&i);
        let v: serde_json::Value = serde_json::from_str(&board.text()).unwrap();
        assert_eq!(v["cert_hashes"].as_array().unwrap().len(), 2);
        assert_eq!(v["world"], "liechtenstein");
        assert!(v.get("route").is_none(), "a free ride has no route key");
        assert!(
            v.get("route_from_server").is_none(),
            "left out unless the server holds the route"
        );
        // A hosted ride's uploaded route: named, and marked as the server's.
        let hosted = JoinInfo {
            route: Some("Karlsruhe - Buhlbach - Lahr".into()),
            route_from_server: true,
            ..info()
        };
        let h: serde_json::Value = serde_json::to_value(&hosted).unwrap();
        assert_eq!(h["route"], "Karlsruhe - Buhlbach - Lahr");
        assert_eq!(h["route_from_server"], true);
        assert!(
            v["join"]
                .as_str()
                .unwrap()
                .starts_with("ocw://203.0.113.7?cert=")
        );
        let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        for k in keys {
            assert!(
                !k.contains("key") && !k.contains("secret") && !k.contains("token"),
                "{k}"
            );
        }
    }

    #[test]
    fn join_json_is_answered_with_cors_and_without_cache() {
        let board = JoinBoard::default();
        // Not ready before the first set.
        let Route::Answer(r) = route(b"GET /join.json HTTP/1.1\r\n\r\n", &board, None, true) else {
            panic!()
        };
        assert!(r.starts_with(b"HTTP/1.1 503"));
        board.set(&info());
        let Route::Answer(r) = route(
            b"GET /join.json?t=1 HTTP/1.1\r\nHost: x\r\n\r\n",
            &board,
            None,
            true,
        ) else {
            panic!()
        };
        let text = String::from_utf8(r).unwrap();
        assert!(text.starts_with("HTTP/1.1 200 OK\r\n"), "{text}");
        assert!(text.contains("Access-Control-Allow-Origin: *\r\n"));
        assert!(text.contains("Cache-Control: no-store\r\n"));
        assert!(text.contains("Connection: close\r\n"));
        assert!(text.ends_with(&board.text()));
        // HEAD: no body; OPTIONS (a preflight): 204; others refused.
        let Route::Answer(r) = route(b"HEAD /join.json HTTP/1.1\r\n\r\n", &board, None, true)
        else {
            panic!()
        };
        assert!(String::from_utf8(r).unwrap().ends_with("\r\n\r\n"));
        let Route::Answer(r) = route(b"OPTIONS /join.json HTTP/1.1\r\n\r\n", &board, None, true)
        else {
            panic!()
        };
        assert!(r.starts_with(b"HTTP/1.1 204"));
        let Route::Answer(r) = route(b"POST /join.json HTTP/1.1\r\n\r\n", &board, None, true)
        else {
            panic!()
        };
        assert!(r.starts_with(b"HTTP/1.1 405"));
    }

    #[test]
    fn other_requests_pass_on_upgrades_unchanged() {
        let board = JoinBoard::default();
        let ws = b"GET /rtc?access_token=x HTTP/1.1\r\nHost: a\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n";
        assert_eq!(route(ws, &board, None, true), Route::Pass(ws.to_vec()));
        // A plain request: Connection: close instead of keep-alive.
        let plain = b"GET /rtc/validate HTTP/1.1\r\nHost: a\r\nConnection: keep-alive\r\n\r\n";
        assert_eq!(
            route(plain, &board, None, true),
            Route::Pass(
                b"GET /rtc/validate HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n".to_vec()
            )
        );
        // Without an upstream: 404.
        let Route::Answer(r) = route(plain, &board, None, false) else {
            panic!()
        };
        assert!(r.starts_with(b"HTTP/1.1 404"));
    }

    /// Over real sockets: `/join.json` answered, a WebSocket-like request
    /// joined to the upstream both ways.
    #[test]
    fn serves_and_passes_on_over_tcp() {
        use std::io::{Read, Write};
        let up = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let up_addr = up.local_addr().unwrap();
        let echo = std::thread::spawn(move || {
            let (mut s, _) = up.accept().unwrap();
            let mut got = [0u8; 4096];
            let mut n = 0;
            while !got[..n].ends_with(b"ping") {
                n += s.read(&mut got[n..]).unwrap();
            }
            s.write_all(b"HTTP/1.1 101 Switching Protocols\r\n\r\npong")
                .unwrap();
            String::from_utf8_lossy(&got[..n]).into_owned()
        });
        let board = JoinBoard::default();
        board.set(&info());
        let front =
            JoinFront::spawn("127.0.0.1:0".parse().unwrap(), Some(up_addr), board.clone()).unwrap();
        let mut c = std::net::TcpStream::connect(front.local_addr()).unwrap();
        c.write_all(b"GET /join.json HTTP/1.1\r\nHost: x\r\n\r\n")
            .unwrap();
        let mut text = String::new();
        c.read_to_string(&mut text).unwrap();
        assert!(text.starts_with("HTTP/1.1 200") && text.ends_with(&board.text()));
        let mut ws = std::net::TcpStream::connect(front.local_addr()).unwrap();
        ws.write_all(b"GET /rtc HTTP/1.1\r\nUpgrade: websocket\r\n\r\nping")
            .unwrap();
        let mut reply = [0u8; 64];
        let mut n = 0;
        while !reply[..n].ends_with(b"pong") {
            n += ws.read(&mut reply[n..]).unwrap();
        }
        let seen = echo.join().unwrap();
        assert!(
            seen.starts_with("GET /rtc HTTP/1.1\r\nUpgrade: websocket\r\n\r\n"),
            "{seen}"
        );
    }

    /// More answers of a server ([`ExtraRoutes`]) come before passing
    /// on; `/join.json` stays the endpoint's own.
    #[test]
    fn extra_routes_answer_before_passing_on() {
        struct Hello;
        impl ExtraRoutes for Hello {
            fn answer(&self, method: &str, path: &str, _head: &str) -> Option<Vec<u8>> {
                (path == "/" || path == PATH)
                    .then(|| response(200, "OK", "text/plain", b"hello\n", method))
            }
        }
        let board = JoinBoard::default();
        board.set(&info());
        let extra: &dyn ExtraRoutes = &Hello;
        let Route::Answer(r) = route(b"GET / HTTP/1.1\r\n\r\n", &board, Some(extra), true) else {
            panic!()
        };
        assert!(String::from_utf8(r).unwrap().ends_with("hello\n"));
        assert_eq!(
            route(
                b"GET /join.json HTTP/1.1\r\n\r\n",
                &board,
                Some(extra),
                true
            ),
            route(b"GET /join.json HTTP/1.1\r\n\r\n", &board, None, true)
        );
        assert!(matches!(
            route(b"GET /rtc HTTP/1.1\r\n\r\n", &board, Some(extra), true),
            Route::Pass(_)
        ));
    }

    /// A planned ride (made-up title) for the notice tests.
    fn planned(room: &str) -> RoomNotice {
        RoomNotice {
            room: room.into(),
            state: NoticeState::Planned,
            opens_at: 1_800_000_000_000,
            starts_at: 1_800_000_900_000,
            ends_at: Some(1_800_005_400_000),
            ended_at: None,
            title: Some("Ada Rider's Sunday loop".into()),
            world: Some("liechtenstein".into()),
            route: Some("Vaduz Loop".into()),
            km: Some(42.5),
            climb_m: Some(610.0),
            kind: Some("group_ride".into()),
            reason: None,
            results: None,
            calendar: Some("https://accounts.example.org/rides/7.ics".into()),
            page: Some("https://accounts.example.org/rides/7".into()),
        }
    }

    fn get(board: &JoinBoard, target: &str) -> (String, serde_json::Value) {
        let head = format!("GET {target} HTTP/1.1\r\nHost: x\r\n\r\n");
        let Route::Answer(b) = route(head.as_bytes(), board, None, false) else {
            panic!("passed on")
        };
        let text = String::from_utf8(b).unwrap();
        let (head, body) = text.split_once("\r\n\r\n").unwrap();
        (head.to_string(), serde_json::from_str(body).unwrap())
    }

    /// Spec 6.2 *Waiting for a ride's room* (R1): a room that is not open
    /// answers 404 as before, now with JSON saying what the ride is.
    #[test]
    fn rooms_not_open_answer_their_notice() {
        let board = JoinBoard::default();
        board.set(&info());
        let mut ended = planned("ride-8");
        ended.state = NoticeState::Ended;
        ended.ended_at = Some(1_800_005_500_000);
        ended.results = Some("https://accounts.example.org/rides/8/results".into());
        let mut cancelled = planned("ride-9");
        cancelled.state = NoticeState::Cancelled;
        let mut failed = planned("ride-10");
        failed.state = NoticeState::Failed;
        failed.reason = Some("its world did not load".into());
        board.set_notices(vec![planned("ride-7"), ended, cancelled, failed]);

        let (head, v) = get(&board, "/join.json?room=ride-7");
        assert!(head.starts_with("HTTP/1.1 404 Not Found"), "{head}");
        assert!(head.contains("Content-Type: application/json"), "{head}");
        assert!(head.contains("Access-Control-Allow-Origin: *"), "{head}");
        assert_eq!(v["room"], "ride-7");
        assert_eq!(v["state"], "planned");
        assert_eq!(v["opens_at"], 1_800_000_000_000_i64);
        assert_eq!(v["starts_at"], 1_800_000_900_000_i64);
        assert_eq!(v["ends_at"], 1_800_005_400_000_i64);
        assert_eq!(v["title"], "Ada Rider's Sunday loop");
        assert_eq!(v["km"], 42.5);
        assert_eq!(v["calendar"], "https://accounts.example.org/rides/7.ics");
        assert_eq!(v["waiting"], 0);
        assert!(v["now"].as_i64().unwrap() > 1_700_000_000_000);
        assert!(v.get("ended_at").is_none() && v.get("reason").is_none());

        let (_, v) = get(&board, "/join.json?room=ride-8");
        assert_eq!(v["state"], "ended");
        assert_eq!(v["ended_at"], 1_800_005_500_000_i64);
        assert_eq!(v["results"], "https://accounts.example.org/rides/8/results");
        let (_, v) = get(&board, "/join.json?room=ride-9");
        assert_eq!(v["state"], "cancelled");
        let (_, v) = get(&board, "/join.json?room=ride-10");
        assert_eq!(v["state"], "failed");
        assert_eq!(v["reason"], "its world did not load");

        // Unknown: only room, state and now.
        let (head, v) = get(&board, "/join.json?room=ride-99");
        assert!(head.starts_with("HTTP/1.1 404"), "{head}");
        let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys.len(), 3, "{v}");
        assert_eq!(v["room"], "ride-99");
        assert_eq!(v["state"], "unknown");
        assert!(v["now"].is_i64());

        // set_notices replaces them all.
        board.set_notices(vec![planned("ride-11")]);
        assert_eq!(get(&board, "/join.json?room=ride-7").1["state"], "unknown");
        assert_eq!(get(&board, "/join.json?room=ride-11").1["state"], "planned");

        // The notice reads back (the hosting service may write it as JSON).
        let text = serde_json::to_string(&planned("ride-7")).unwrap();
        let back: RoomNotice = serde_json::from_str(&text).unwrap();
        assert_eq!(back, planned("ride-7"));
        let lean: RoomNotice = serde_json::from_str(
            r#"{"room":"ride-1","state":"planned","opens_at":1,"starts_at":2,"extra":true}"#,
        )
        .unwrap();
        assert_eq!(lean.title, None);
    }

    /// An open room's join info wins over its notice; the main room is
    /// never a notice.
    #[test]
    fn an_open_room_wins_over_its_notice() {
        let board = JoinBoard::default();
        board.set(&info());
        let mut room = info();
        room.room = Some("ride-7".into());
        board.set_rooms(&[room.with_query()]);
        board.set_notices(vec![planned("ride-7"), planned("main")]);
        let Route::Answer(r) = route(
            b"GET /join.json?room=ride-7&wait=abc HTTP/1.1\r\n\r\n",
            &board,
            None,
            false,
        ) else {
            panic!()
        };
        let text = String::from_utf8(r).unwrap();
        assert!(text.starts_with("HTTP/1.1 200 OK"), "{text}");
        assert!(text.contains("\"room\": \"ride-7\""), "{text}");
        assert!(!text.contains("planned"), "{text}");
        let Route::Answer(r) = route(
            b"GET /join.json?room=main HTTP/1.1\r\n\r\n",
            &board,
            None,
            false,
        ) else {
            panic!()
        };
        assert!(String::from_utf8(r).unwrap().ends_with(&board.text()));
    }

    /// R5: pages that wait send a token with each poll; distinct tokens of
    /// the last 90 s are `waiting`.
    #[test]
    fn waiting_pages_are_counted_and_expire() {
        let board = JoinBoard::default();
        board.set_notices(vec![planned("ride-7"), planned("ride-8")]);
        let wait = |room: &str, token: Option<&str>, now: i64| match board.answer(
            Some(room),
            token,
            now,
        ) {
            JoinAnswer::NotOpen(b) => {
                let v: serde_json::Value = serde_json::from_str(&b).unwrap();
                assert_eq!(v["now"], now);
                v["waiting"].as_u64().unwrap()
            }
            JoinAnswer::Info(_) => panic!("open"),
        };
        let t0 = 1_800_000_000_000;
        assert_eq!(wait("ride-7", Some("bea-1"), t0), 1);
        assert_eq!(wait("ride-7", Some("bea-1"), t0 + 1_000), 1, "same page");
        assert_eq!(wait("ride-7", Some("cleo_2"), t0 + 2_000), 2);
        assert_eq!(wait("ride-8", Some("dora"), t0 + 3_000), 1, "per room");
        assert_eq!(
            wait("ride-7", None, t0 + 4_000),
            2,
            "a look without waiting"
        );
        // bea-1 last seen at t0 + 1 s: gone 90 s later.
        assert_eq!(wait("ride-7", None, t0 + 91_000), 1);
        // cleo_2 polls on and stays.
        assert_eq!(wait("ride-7", Some("cleo_2"), t0 + 91_500), 1);
        assert_eq!(wait("ride-7", None, t0 + 181_000), 1);
        assert_eq!(wait("ride-7", None, t0 + 181_500), 0);
        // A room whose notice is gone loses its tokens; unknown rooms keep none.
        assert_eq!(wait("ride-8", Some("dora"), t0 + 200_000), 1);
        board.set_notices(vec![planned("ride-7")]);
        let _ = board.answer(Some("ride-99"), Some("eve"), t0 + 200_000);
        assert_eq!(board.waiting.lock().unwrap().len(), 0);
    }

    /// The tokens kept are bounded: the oldest go first.
    #[test]
    fn waiting_tokens_are_bounded() {
        let board = JoinBoard::default();
        board.set_notices(vec![planned("ride-7"), planned("ride-8")]);
        let t0 = 1_800_000_000_000;
        for i in 0..MAX_WAIT_TOKENS {
            let _ = board.answer(Some("ride-8"), Some(&format!("t{i}")), t0 + (i as i64 % 50));
        }
        assert_eq!(board.waiting.lock().unwrap().len(), MAX_WAIT_TOKENS);
        let _ = board.answer(Some("ride-7"), Some("late"), t0 + 60);
        let w = board.waiting.lock().unwrap();
        assert_eq!(w.len(), MAX_WAIT_TOKENS);
        assert!(w.contains("ride-7", "late"));
        assert!(!w.contains("ride-8", "t0"), "the oldest went");
    }

    /// Tokens that are not 1 – 32 of `[A-Za-z0-9_-]` are ignored.
    #[test]
    fn bad_waiting_tokens_are_ignored() {
        assert!(valid_wait_token("aZ09_-"));
        assert!(valid_wait_token(&"x".repeat(32)));
        for bad in ["", &"x".repeat(33), "a%20b", "a.b", "ä", "a b", "a+b"] {
            assert!(!valid_wait_token(bad), "{bad:?}");
        }
        let board = JoinBoard::default();
        board.set_notices(vec![planned("ride-7")]);
        for t in [
            "/join.json?room=ride-7&wait=",
            "/join.json?room=ride-7&wait=a%2Fb",
            "/join.json?room=ride-7&wait=a.b",
            &format!("/join.json?room=ride-7&wait={}", "y".repeat(33)),
        ] {
            assert_eq!(get(&board, t).1["waiting"], 0, "{t}");
        }
        assert_eq!(
            get(&board, "/join.json?room=ride-7&wait=ok-1").1["waiting"],
            1
        );
    }

    /// HEAD, OPTIONS and other methods are as before for a room that is
    /// not open: HEAD no body (404), OPTIONS 204, POST 405.
    #[test]
    fn head_and_options_are_unchanged_for_notices() {
        let board = JoinBoard::default();
        board.set(&info());
        board.set_notices(vec![planned("ride-7")]);
        let answer = |head: &[u8]| match route(head, &board, None, true) {
            Route::Answer(b) => String::from_utf8(b).unwrap(),
            Route::Pass(_) => panic!("passed on"),
        };
        let h = answer(b"HEAD /join.json?room=ride-7&wait=abc HTTP/1.1\r\n\r\n");
        assert!(
            h.starts_with("HTTP/1.1 404") && h.ends_with("\r\n\r\n"),
            "{h}"
        );
        assert!(h.contains("Content-Type: application/json"));
        let h = answer(b"HEAD /join.json?room=nope HTTP/1.1\r\n\r\n");
        assert!(
            h.starts_with("HTTP/1.1 404") && h.ends_with("\r\n\r\n"),
            "{h}"
        );
        let o = answer(b"OPTIONS /join.json?room=ride-7 HTTP/1.1\r\n\r\n");
        assert!(o.starts_with("HTTP/1.1 204"), "{o}");
        assert!(o.contains("Access-Control-Allow-Origin: *"));
        assert!(o.contains("Access-Control-Allow-Methods: GET, HEAD, OPTIONS"));
        let p = answer(b"POST /join.json?room=ride-7 HTTP/1.1\r\n\r\n");
        assert!(p.starts_with("HTTP/1.1 405"), "{p}");
    }

    /// Regression at the HTTP layer (spec 6.2 *Waiting for a ride's room*):
    /// a page asking the real listener for a planned ride's room before it
    /// opens gets a 404 whose body is the notice as JSON, readable from
    /// any origin – not a "no such room" text.
    #[test]
    fn a_planned_rooms_404_json_over_tcp() {
        use std::io::{Read, Write};
        let board = JoinBoard::default();
        board.set(&info());
        board.set_notices(vec![planned("ride-7")]);
        let front = JoinFront::spawn("127.0.0.1:0".parse().unwrap(), None, board).unwrap();
        let mut c = std::net::TcpStream::connect(front.local_addr()).unwrap();
        c.write_all(
            b"GET /join.json?room=ride-7&wait=page-1 HTTP/1.1\r\nHost: x\r\nOrigin: https://ride.example.org\r\n\r\n",
        )
        .unwrap();
        let mut text = String::new();
        c.read_to_string(&mut text).unwrap();
        let (head, body) = text.split_once("\r\n\r\n").unwrap();
        assert!(head.starts_with("HTTP/1.1 404"), "{head}");
        assert!(head.contains("Content-Type: application/json"), "{head}");
        assert!(head.contains("Access-Control-Allow-Origin: *"), "{head}");
        let v: serde_json::Value = serde_json::from_str(body).unwrap();
        assert_eq!(v["state"], "planned");
        assert_eq!(v["opens_at"], 1_800_000_000_000_i64);
        assert_eq!(v["starts_at"], 1_800_000_900_000_i64);
        assert_eq!(v["waiting"], 1);
    }
}
