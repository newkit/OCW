//! Waiting for a hosted ride's room (spec 6.2 *Rooms*, *Waiting for a
//! ride's room*; decisions R2 – R5 of 2026-12-16), Bevy-free and shared by
//! the browser page (mirrored in `apps/web/web/ocw-room-wait.js`) and the
//! start room's cards of planned rides (`crate::menu::planned`, spec 3.2.8
//! stage 8).
//!
//! A join link (`?together=1&room=ride-7`) may be opened before the ride's
//! room is open – rooms open 15 min before the start. The server's join
//! info then answers 404 with what it knows of the ride ([`RoomAnswer`]:
//! `planned`, `ended`, `cancelled`, `failed` or `unknown`, its own clock
//! `now`, the times); an old server answers 404 with the text "no such
//! room" ([`Reply::from_http`] reads that as unknown, with the old words).
//!
//! [`card`] turns the answer into what the waiting card shows, by phase:
//!
//! - [`Phase::Far`]: more than an hour before the room opens (R3 (b)): the
//!   date and time, *Add to calendar*, the ride's page; no polling – a
//!   page left open polls once at `opens_at − 1 h` ([`poll_delay_ms`]);
//! - [`Phase::Live`]: the last hour: "Room opens in 12:34", "Start 18:00 ·
//!   in 27:34", "3 riders waiting" (R5 (b)); polls every 30 s, in the last
//!   60 s (spread over its first 5 s) every 2 s with jitter, and joins by
//!   itself on the first 200 (R2);
//! - the end states, each a clear card: ended (with the results), cancelled,
//!   failed (with the reason), unknown – and only a real network failure
//!   ([`Reply::Unreachable`]: no answer, 5xx) says the server cannot be
//!   reached.
//!
//! The countdowns use the server's clock ([`ServerClock`]: the offset of its
//! `now` from the client's clock), so a wrong client clock does not matter;
//! the times are shown in the rider's local time (`tz`: minutes east of UTC
//! at an instant).

use serde::Serialize;
use serde_json::Value;

/// The live phase (countdown, polling, auto-join) starts this long before
/// the room opens (R3 (b)).
pub const LIVE_BEFORE_MS: i64 = 3_600_000;
/// Polls in the live phase, before the last minute (± 10 % jitter).
pub const POLL_MS: f64 = 30_000.0;
/// The last minute before the room opens: polls every 2 s (± 0.5 s).
pub const FAST_WINDOW_MS: i64 = 60_000;
/// The fast polls, 1.5 – 2.5 s.
pub const FAST_POLL_MS: f64 = 1_500.0;
/// The jitter range of the fast polls.
pub const FAST_JITTER_MS: f64 = 1_000.0;
/// After the room should have opened, the fast polls go on this long;
/// then every 10 s (± 10 %) while the server still says planned.
pub const LATE_FAST_MS: i64 = 120_000;
/// The late polls.
pub const LATE_POLL_MS: f64 = 10_000.0;
/// The first poll of the last minute is spread over this long: else all who
/// wait would ask in the same second.
pub const FAST_SPREAD_MS: f64 = 5_000.0;
/// The far page's one poll at `opens_at − 1 h` is spread over this long.
pub const FAR_JITTER_MS: f64 = 30_000.0;
/// The longest a text from the server is shown (characters).
pub const TEXT_MAX: usize = 80;
/// The longest wait token (`&wait=`; `[A-Za-z0-9_-]`).
pub const TOKEN_MAX: usize = 32;

/// What the server says of a room that is not open.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RoomState {
    Planned,
    Ended,
    Cancelled,
    Failed,
    Unknown,
}

impl RoomState {
    pub fn parse(s: &str) -> Option<RoomState> {
        Some(match s {
            "planned" => RoomState::Planned,
            "ended" => RoomState::Ended,
            "cancelled" => RoomState::Cancelled,
            "failed" => RoomState::Failed,
            "unknown" => RoomState::Unknown,
            _ => return None,
        })
    }
}

/// The 404 answer of `join.json?room=…` for a room that is not open.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RoomAnswer {
    /// The room asked for (the link's, shown when there is no title).
    pub room: String,
    pub state: Option<RoomState>,
    /// An old server's plain "no such room" (state unknown, old words).
    pub legacy: bool,
    /// The server's clock (ms since the epoch).
    pub now: Option<i64>,
    pub opens_at: Option<i64>,
    pub starts_at: Option<i64>,
    pub ends_at: Option<i64>,
    pub ended_at: Option<i64>,
    pub title: Option<String>,
    pub world: Option<String>,
    pub route: Option<String>,
    pub km: Option<f64>,
    pub climb_m: Option<f64>,
    pub kind: Option<String>,
    pub reason: Option<String>,
    pub results: Option<String>,
    pub calendar: Option<String>,
    pub page: Option<String>,
    pub waiting: Option<u64>,
}

/// What one fetch of the join info gave.
#[derive(Clone, Debug, PartialEq)]
pub enum Reply {
    /// 200: the room is open – join as before (the body is the JoinInfo).
    Open,
    /// 404 (or another 4xx): the server answered, the room is not open.
    Room(Box<RoomAnswer>),
    /// No answer (the fetch threw) or a server error (5xx): the only case
    /// that says the server cannot be reached.
    Unreachable(String),
}

impl Reply {
    /// Sorts an HTTP answer to `join.json?room=ROOM`.
    pub fn from_http(status: u16, body: &str, room: &str) -> Reply {
        if (200..300).contains(&status) {
            return Reply::Open;
        }
        if !(400..500).contains(&status) {
            return Reply::Unreachable(format!("HTTP {status}"));
        }
        let json = serde_json::from_str::<Value>(body).ok();
        let answer = json
            .as_ref()
            .and_then(|v| RoomAnswer::from_json(v, room))
            .unwrap_or_else(|| RoomAnswer {
                room: room.to_string(),
                state: Some(RoomState::Unknown),
                legacy: true,
                ..RoomAnswer::default()
            });
        Reply::Room(Box::new(answer))
    }

    /// A fetch that threw (no answer at all).
    pub fn network_error(error: &str) -> Reply {
        Reply::Unreachable(clean(error, 200).unwrap_or_else(|| "no answer".into()))
    }
}

fn int(v: &Value, key: &str) -> Option<i64> {
    let x = v.get(key)?.as_f64()?;
    (x.is_finite() && x.abs() < 1e15).then(|| x.round() as i64)
}

fn num(v: &Value, key: &str) -> Option<f64> {
    let x = v.get(key)?.as_f64()?;
    (x.is_finite() && (0.0..1e7).contains(&x)).then_some(x)
}

fn text(v: &Value, key: &str) -> Option<String> {
    clean(v.get(key)?.as_str()?, TEXT_MAX)
}

/// A server text as shown: no control characters, trimmed, at most `max`
/// characters (cut with "…"); `None` when nothing is left.
pub fn clean(s: &str, max: usize) -> Option<String> {
    let kept: String = s
        .chars()
        .filter(|c| !(c.is_control()))
        .collect::<String>()
        .trim()
        .to_string();
    if kept.is_empty() {
        return None;
    }
    let n = kept.chars().count();
    Some(if n > max {
        let mut cut: String = kept.chars().take(max - 1).collect();
        cut = cut.trim_end().to_string();
        cut.push('…');
        cut
    } else {
        kept
    })
}

/// A link from the server: `https://…` or a path on its own site (`/…`);
/// anything else (other schemes, spaces, quotes) is dropped.
pub fn link(s: &str) -> Option<String> {
    let ok_chars = !s.chars().any(|c| {
        c.is_whitespace() || c.is_control() || matches!(c, '"' | '\'' | '<' | '>' | '\\' | '`')
    });
    let ok_start =
        (s.starts_with("https://") && s.len() > 8) || (s.starts_with('/') && !s.starts_with("//"));
    (ok_chars && ok_start && s.len() <= 2048).then(|| s.to_string())
}

impl RoomAnswer {
    /// The server's JSON answer; `None` when it is not one (an old
    /// server's text, a proxy's page).
    pub fn from_json(v: &Value, room: &str) -> Option<RoomAnswer> {
        let state = RoomState::parse(v.get("state")?.as_str()?)?;
        let link_of = |k: &str| v.get(k).and_then(Value::as_str).and_then(link);
        Some(RoomAnswer {
            room: room.to_string(),
            state: Some(state),
            legacy: false,
            now: int(v, "now"),
            opens_at: int(v, "opens_at"),
            starts_at: int(v, "starts_at"),
            ends_at: int(v, "ends_at"),
            ended_at: int(v, "ended_at"),
            title: text(v, "title"),
            world: text(v, "world"),
            route: text(v, "route"),
            km: num(v, "km"),
            climb_m: num(v, "climb_m"),
            kind: text(v, "kind"),
            reason: clean(v.get("reason").and_then(Value::as_str).unwrap_or(""), 200),
            results: link_of("results"),
            calendar: link_of("calendar"),
            page: link_of("page"),
            waiting: int(v, "waiting")
                .filter(|n| (0..1_000_000).contains(n))
                .map(|n| n as u64),
        })
    }

    /// The ride's name on the card: its title, else "ride-7".
    pub fn name(&self) -> String {
        self.title
            .clone()
            .or_else(|| clean(&self.room, TEXT_MAX))
            .unwrap_or_else(|| "this ride".into())
    }
}

/// The server's clock as seen from the client: `server = client + offset`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ServerClock {
    pub offset_ms: i64,
}

impl ServerClock {
    /// From an answer's `now`, the client's clock when the request left and
    /// when the answer came (the server's `now` is taken as the middle).
    /// Without `now` the client's clock is used.
    pub fn from_answer(server_now: Option<i64>, sent_ms: i64, received_ms: i64) -> ServerClock {
        match server_now {
            Some(now) => ServerClock {
                offset_ms: now - (sent_ms + (received_ms - sent_ms).max(0) / 2),
            },
            None => ServerClock::default(),
        }
    }

    pub fn server_now(self, client_ms: i64) -> i64 {
        client_ms + self.offset_ms
    }

    /// The computer's clock was put `ms` further (less than 0: back): the
    /// server's time stays.
    pub fn moved(self, ms: i64) -> ServerClock {
        ServerClock {
            offset_ms: self.offset_ms - ms,
        }
    }

    /// The clock after another answer: each says it a little differently, by
    /// how long it was under way. A countdown does not jump for that; a
    /// difference over a second is a clock that was put right.
    pub fn follow(self, new: ServerClock) -> ServerClock {
        if (new.offset_ms - self.offset_ms).abs() > 1_000 {
            new
        } else {
            self
        }
    }
}

/// Where the waiting page is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    /// More than an hour before the room opens: date, calendar, no polls.
    Far,
    /// The last hour (and after `opens_at` while the server still says
    /// planned): the countdown, polls, the auto-join.
    Live,
    /// The room answered 200: joining as before.
    Joining,
    Ended,
    Cancelled,
    Failed,
    /// No such ride (also an old server's "no such room").
    Unknown,
    /// No answer or a server error.
    Unreachable,
}

impl Phase {
    /// The phases that keep the page polling.
    pub fn waits(self) -> bool {
        matches!(self, Phase::Far | Phase::Live)
    }
}

/// The phase of a reply at the server's time `server_now`.
pub fn phase(reply: &Reply, server_now: i64) -> Phase {
    match reply {
        Reply::Open => Phase::Joining,
        Reply::Unreachable(_) => Phase::Unreachable,
        Reply::Room(a) => match a.state.unwrap_or(RoomState::Unknown) {
            RoomState::Planned => match a.opens_at {
                Some(opens) if server_now < opens - LIVE_BEFORE_MS => Phase::Far,
                _ => Phase::Live,
            },
            RoomState::Ended => Phase::Ended,
            RoomState::Cancelled => Phase::Cancelled,
            RoomState::Failed => Phase::Failed,
            RoomState::Unknown => Phase::Unknown,
        },
    }
}

/// When to fetch the join info again (ms from now, the moment the reply
/// came), `jitter` in [0, 1): far → at `opens_at − 1 h` (spread over 30 s);
/// live → every 30 s ± 10 %, but not past the start of the last minute (and
/// 5 s, spread);
/// the last minute and two minutes after `opens_at` → 1.5 – 2.5 s; later
/// still planned → 10 s ± 10 %; `None` for every other phase.
pub fn poll_delay_ms(reply: &Reply, server_now: i64, jitter: f64) -> Option<u64> {
    let j = if jitter.is_finite() {
        jitter.clamp(0.0, 1.0)
    } else {
        0.5
    };
    let Reply::Room(a) = reply else { return None };
    if a.state != Some(RoomState::Planned) {
        return None;
    }
    let around = |ms: f64| ms * (0.9 + 0.2 * j);
    let delay = match a.opens_at {
        None => around(POLL_MS),
        Some(opens) => {
            let rem = opens - server_now;
            if rem > LIVE_BEFORE_MS {
                (rem - LIVE_BEFORE_MS) as f64 + j * FAR_JITTER_MS
            } else if rem > FAST_WINDOW_MS {
                around(POLL_MS)
                    .min((rem - FAST_WINDOW_MS) as f64 + j * FAST_SPREAD_MS)
                    .max(1_000.0)
            } else if rem > -LATE_FAST_MS {
                FAST_POLL_MS + j * FAST_JITTER_MS
            } else {
                around(LATE_POLL_MS)
            }
        }
    };
    Some(delay.round().max(0.0) as u64)
}

/// A countdown: "12:34", "1:02:03"; seconds rounded up (it says 0:01 until
/// the moment), never below 0:00.
pub fn countdown(ms: i64) -> String {
    let s = (ms.max(0) + 999) / 1000;
    let (h, m, s) = (s / 3600, (s / 60) % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

const WEEKDAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];
const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// A local calendar day and time of an instant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Local {
    /// Days since 1970-01-01 (local).
    pub day: i64,
    pub year: i64,
    pub month: u32,
    pub mday: u32,
    /// 0 = Monday.
    pub weekday: u32,
    pub hour: u32,
    pub minute: u32,
}

/// The local time of `ms` with the zone's offset `tz_min` (minutes east).
pub fn local(ms: i64, tz_min: i32) -> Local {
    let t = ms.div_euclid(60_000) + tz_min as i64; // local minutes
    let day = t.div_euclid(1440);
    let min = t.rem_euclid(1440);
    // Civil from days (H. Hinnant).
    let z = day + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let mday = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + if month <= 2 { 1 } else { 0 };
    Local {
        day,
        year,
        month,
        mday,
        weekday: (day + 3).rem_euclid(7) as u32,
        hour: (min / 60) as u32,
        minute: (min % 60) as u32,
    }
}

/// "18:00".
pub fn hhmm(l: Local) -> String {
    format!("{:02}:{:02}", l.hour, l.minute)
}

/// "today at 17:45", "tomorrow at 17:45", "on Wednesday 17 December at
/// 17:45" (another year: "… December 2027 at …"), seen from `now`.
pub fn when(l: Local, now: Local) -> String {
    match l.day - now.day {
        0 => format!("today at {}", hhmm(l)),
        1 => format!("tomorrow at {}", hhmm(l)),
        -1 => format!("yesterday at {}", hhmm(l)),
        _ => format!("on {} at {}", date(l, now), hhmm(l)),
    }
}

/// "Wednesday 17 December" (with the year when it is not `now`'s).
pub fn date(l: Local, now: Local) -> String {
    let wd = WEEKDAYS[l.weekday as usize % 7];
    let mo = MONTHS[(l.month as usize + 11) % 12];
    if l.year == now.year {
        format!("{wd} {} {mo}", l.mday)
    } else {
        format!("{wd} {} {mo} {}", l.mday, l.year)
    }
}

/// The ride's kind as the server says it (`group`, `race`, `tt`) in words;
/// another kind as given, its first letter capitalised.
pub fn kind_label(kind: &str) -> String {
    match kind {
        "group" => "Group ride".into(),
        "race" => "Race".into(),
        "tt" => "Time trial".into(),
        _ => {
            let mut c = kind.chars();
            c.next()
                .map(|f| f.to_ascii_uppercase().to_string() + c.as_str())
                .unwrap_or_default()
        }
    }
}

/// "Group ride · Black Forest north · Feldberg loop · 42 km · 850 m climb".
pub fn about(a: &RoomAnswer) -> String {
    let mut parts: Vec<String> = Vec::new();
    parts.extend(a.kind.as_deref().map(kind_label));
    parts.extend(a.world.iter().cloned());
    parts.extend(a.route.iter().cloned());
    if let Some(km) = a.km {
        let tenths = (km * 10.0).round() as i64;
        parts.push(if tenths >= 100 || tenths % 10 == 0 {
            format!("{} km", (tenths + 5) / 10)
        } else {
            format!("{}.{} km", tenths / 10, tenths % 10)
        });
    }
    if let Some(c) = a.climb_m {
        parts.push(format!("{} m climb", c.round() as i64));
    }
    parts.join(" · ")
}

/// "3 riders waiting", "1 rider waiting"; "" for none or not said.
pub fn waiting_text(n: Option<u64>) -> String {
    match n {
        Some(1) => "1 rider waiting".into(),
        Some(n) if n > 1 => format!("{n} riders waiting"),
        _ => String::new(),
    }
}

/// A link of the card. `#cancel` stops waiting and goes back; `""` loads
/// the page again (Try again); `./` is the rides.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Link {
    pub label: String,
    pub url: String,
}

fn l(label: &str, url: &str) -> Link {
    Link {
        label: label.into(),
        url: url.into(),
    }
}

/// What the card shows.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Card {
    pub phase: Phase,
    /// The ride's title, or the end state's sentence.
    pub heading: String,
    /// Kind, world, route, distance and climb.
    pub about: String,
    /// "Room opens in 12:34" (large).
    pub big: String,
    /// "Start 18:00 · in 27:34".
    pub small: String,
    /// "3 riders waiting".
    pub waiting: String,
    /// A line of explanation.
    pub note: String,
    pub links: Vec<Link>,
}

/// The card for `reply` at the server's time `server_now`; `tz` gives the
/// rider's zone offset (minutes east of UTC) at an instant.
pub fn card(reply: &Reply, server_now: i64, tz: &dyn Fn(i64) -> i32) -> Card {
    let ph = phase(reply, server_now);
    let at = |ms: i64| local(ms, tz(ms));
    let today = at(server_now);
    let mut c = Card {
        phase: ph,
        heading: String::new(),
        about: String::new(),
        big: String::new(),
        small: String::new(),
        waiting: String::new(),
        note: String::new(),
        links: Vec::new(),
    };
    let rides = l("Rides", "./");
    match reply {
        Reply::Open => {
            c.heading = "The room is open – joining …".into();
        }
        Reply::Unreachable(why) => {
            c.heading = "The public server cannot be reached right now.".into();
            c.note = why.clone();
            c.links = vec![
                l("Try again", ""),
                l("Rides (riding alone works without it)", "./"),
            ];
        }
        Reply::Room(a) => {
            let name = a.name();
            match ph {
                Phase::Far | Phase::Live => {
                    c.heading = name;
                    c.about = about(a);
                    let opens = a.opens_at;
                    let start = a.starts_at;
                    if ph == Phase::Far {
                        let o = at(opens.unwrap_or(server_now));
                        c.big = format!("Room opens {}", when(o, today));
                        if let Some(s) = start {
                            let s = at(s);
                            c.small = if s.day == o.day {
                                format!("Start {}", hhmm(s))
                            } else {
                                format!("Start {}", when(s, today))
                            };
                        }
                        let live = at(opens.unwrap_or(server_now) - LIVE_BEFORE_MS);
                        c.note = format!(
                            "The countdown starts an hour before the room opens ({}); this page then joins the \
                             ride by itself when the room opens. Keep it open, or come back then.",
                            if live.day == today.day {
                                hhmm(live)
                            } else {
                                when(live, today)
                            }
                        );
                        c.links
                            .extend(a.calendar.as_ref().map(|u| l("Add to calendar", u)));
                        c.links.extend(
                            a.page
                                .as_ref()
                                .map(|u| l("The ride's page (e-mail reminder)", u)),
                        );
                        c.links.push(rides);
                    } else {
                        c.big = match opens {
                            Some(o) if o > server_now => {
                                format!("Room opens in {}", countdown(o - server_now))
                            }
                            Some(_) => "Room opening …".into(),
                            None => "The room is not open yet".into(),
                        };
                        if let Some(s) = start {
                            c.small = if s > server_now {
                                format!("Start {} · in {}", hhmm(at(s)), countdown(s - server_now))
                            } else {
                                format!("Start {} · started", hhmm(at(s)))
                            };
                        }
                        c.waiting = waiting_text(a.waiting);
                        c.note = "This page joins the ride by itself when the room opens – keep it open.".into();
                        c.links = vec![l("Cancel", "#cancel"), rides];
                    }
                }
                Phase::Ended => {
                    c.heading = match a.ended_at.or(a.ends_at) {
                        Some(e) => {
                            let e = at(e);
                            if e.day == today.day {
                                format!("{name} ended at {}", hhmm(e))
                            } else {
                                format!("{name} ended {}", when(e, today))
                            }
                        }
                        None => format!("{name} has ended"),
                    };
                    c.about = about(a);
                    c.links.extend(a.results.as_ref().map(|u| l("Results", u)));
                    c.links.push(rides);
                }
                Phase::Cancelled => {
                    c.heading = format!("{name} was cancelled");
                    c.about = about(a);
                    c.note = a.reason.clone().unwrap_or_default();
                    c.links
                        .extend(a.page.as_ref().map(|u| l("The ride's page", u)));
                    c.links.push(rides);
                }
                Phase::Failed => {
                    c.heading = match &a.reason {
                        Some(r) => format!("{name} did not open: {r}"),
                        None => format!("{name} did not open"),
                    };
                    c.about = about(a);
                    c.links
                        .extend(a.page.as_ref().map(|u| l("The ride's page", u)));
                    c.links.push(rides);
                }
                Phase::Unknown => {
                    let room = clean(&a.room, TEXT_MAX).unwrap_or_default();
                    if a.legacy {
                        c.heading =
                            format!("The ride “{room}” is not open on the server (any more).");
                        c.links = vec![l("Try again", ""), rides];
                    } else {
                        c.heading = format!("There is no ride “{room}”");
                        c.note = "Check the link, or pick a ride from the list.".into();
                        c.links = vec![rides];
                    }
                }
                Phase::Joining | Phase::Unreachable => {}
            }
        }
    }
    c
}

/// A wait token is fine: 1 – 32 characters of `[A-Za-z0-9_-]`.
pub fn valid_token(t: &str) -> bool {
    !t.is_empty()
        && t.len() <= TOKEN_MAX
        && t.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// The poll's address: `join_info?room=ROOM&wait=TOKEN` (`&` when the join
/// info has a query already); the main room never waits (no `room`).
pub fn poll_url(join_info: &str, room: &str, token: Option<&str>) -> String {
    if room.is_empty() || room == "main" {
        return join_info.to_string();
    }
    let mut u = format!(
        "{join_info}{}room={}",
        if join_info.contains('?') { '&' } else { '?' },
        encode(room)
    );
    if let Some(t) = token.filter(|t| valid_token(t)) {
        u.push_str("&wait=");
        u.push_str(t);
    }
    u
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const MIN: i64 = 60_000;
    // Wednesday 2026-12-16 17:00 UTC = 18:00 in Zurich (UTC+1).
    const T0: i64 = 1_797_440_400_000;
    const CET: fn(i64) -> i32 = |_| 60;

    fn planned(now: i64, opens: i64) -> Reply {
        let body = json!({"room": "ride-7", "state": "planned", "now": now, "opens_at": opens,
            "starts_at": opens + 15 * MIN, "title": "Feldberg evening ride", "world": "Black Forest north",
            "route": "Feldberg loop", "km": 42.04, "climb_m": 849.6, "kind": "group", "waiting": 3,
            "calendar": "https://ocw.example/rides/ride-7.ics", "page": "/rides/ride-7"});
        Reply::from_http(404, &body.to_string(), "ride-7")
    }

    #[test]
    fn t0_is_wednesday_evening() {
        let l = local(T0, 60);
        assert_eq!(
            (l.year, l.month, l.mday, l.weekday, l.hour, l.minute),
            (2026, 12, 16, 2, 18, 0)
        );
        assert_eq!(date(l, l), "Wednesday 16 December");
        assert_eq!(local(T0, -300).hour, 12);
        // Before 1970 and a leap day.
        let leap = local(951_782_400_000, 0); // 2000-02-29
        assert_eq!((leap.year, leap.month, leap.mday), (2000, 2, 29));
        let old = local(-86_400_000, 0);
        assert_eq!(
            (old.year, old.month, old.mday, old.weekday),
            (1969, 12, 31, 2)
        );
    }

    #[test]
    fn replies_are_sorted() {
        assert_eq!(Reply::from_http(200, "{}", "ride-7"), Reply::Open);
        assert_eq!(
            Reply::from_http(503, "", "ride-7"),
            Reply::Unreachable("HTTP 503".into())
        );
        assert_eq!(
            Reply::from_http(502, "<html>", "r"),
            Reply::Unreachable("HTTP 502".into())
        );
        assert_eq!(
            Reply::network_error("Failed to fetch"),
            Reply::Unreachable("Failed to fetch".into())
        );
        assert_eq!(
            Reply::network_error(""),
            Reply::Unreachable("no answer".into())
        );
        // An old server: 404 "no such room" → unknown, old words.
        let Reply::Room(a) = Reply::from_http(404, "no such room", "ride-7") else {
            panic!()
        };
        assert!(a.legacy);
        assert_eq!(a.state, Some(RoomState::Unknown));
        // JSON without a state, or with one we do not know: also legacy.
        for body in [r#"{"error":"x"}"#, r#"{"state":"exploded"}"#, "[]", ""] {
            let Reply::Room(a) = Reply::from_http(404, body, "ride-7") else {
                panic!()
            };
            assert!(a.legacy, "{body}");
        }
        let Reply::Room(a) = Reply::from_http(404, r#"{"state":"unknown","now":1}"#, "ride-7")
        else {
            panic!()
        };
        assert!(!a.legacy);
        assert_eq!(a.now, Some(1));
    }

    #[test]
    fn every_end_state_has_its_card() {
        let end = |body: Value| {
            card(
                &Reply::from_http(404, &body.to_string(), "ride-7"),
                T0,
                &CET,
            )
        };
        let c = end(
            json!({"state": "ended", "now": T0, "ended_at": T0 + 55 * MIN,
            "results": "https://ocw.example/rides/ride-7/results"}),
        );
        assert_eq!(
            (c.phase, c.heading.as_str()),
            (Phase::Ended, "ride-7 ended at 18:55")
        );
        assert_eq!(
            c.links,
            vec![
                l("Results", "https://ocw.example/rides/ride-7/results"),
                l("Rides", "./")
            ]
        );
        let c = end(json!({"state": "ended", "ends_at": T0 - 1440 * MIN, "title": "Tuesday race"}));
        assert_eq!(c.heading, "Tuesday race ended yesterday at 18:00");
        let c = end(json!({"state": "ended"}));
        assert_eq!(c.heading, "ride-7 has ended");
        assert_eq!(c.links, vec![l("Rides", "./")]);
        let c =
            end(json!({"state": "cancelled", "reason": "storm warning", "page": "/rides/ride-7"}));
        assert_eq!(
            (c.phase, c.heading.as_str(), c.note.as_str()),
            (Phase::Cancelled, "ride-7 was cancelled", "storm warning")
        );
        let c = end(json!({"state": "failed", "reason": "the world could not be loaded"}));
        assert_eq!(
            c.heading,
            "ride-7 did not open: the world could not be loaded"
        );
        assert_eq!(
            end(json!({"state": "failed"})).heading,
            "ride-7 did not open"
        );
        let c = end(json!({"state": "unknown"}));
        assert_eq!(
            (c.phase, c.heading.as_str()),
            (Phase::Unknown, "There is no ride “ride-7”")
        );
        assert_eq!(c.links, vec![l("Rides", "./")]);
        let c = card(&Reply::from_http(404, "no such room", "ride-7"), T0, &CET);
        assert_eq!(
            c.heading,
            "The ride “ride-7” is not open on the server (any more)."
        );
        assert!(!c.heading.contains("cannot be reached"));
        // Only a real network failure says so.
        let c = card(&Reply::Unreachable("HTTP 503".into()), T0, &CET);
        assert_eq!(c.phase, Phase::Unreachable);
        assert!(c.heading.contains("cannot be reached"));
        for p in [
            Phase::Ended,
            Phase::Cancelled,
            Phase::Failed,
            Phase::Unknown,
        ] {
            assert!(!p.waits());
        }
    }

    #[test]
    fn far_card_shows_the_date_and_the_calendar() {
        // Opens tomorrow 17:45 local, now today 18:00.
        let opens = T0 + (24 * 60 - 15) * MIN;
        let r = planned(T0, opens);
        let c = card(&r, T0, &CET);
        assert_eq!(c.phase, Phase::Far);
        assert_eq!(c.heading, "Feldberg evening ride");
        assert_eq!(
            c.about,
            "Group ride · Black Forest north · Feldberg loop · 42 km · 850 m climb"
        );
        assert_eq!(c.big, "Room opens tomorrow at 17:45");
        assert_eq!(c.small, "Start 18:00");
        assert!(c.note.contains("tomorrow at 16:45"), "{}", c.note);
        assert_eq!(c.waiting, "", "no count before the live phase");
        assert_eq!(
            c.links,
            vec![
                l("Add to calendar", "https://ocw.example/rides/ride-7.ics"),
                l("The ride's page (e-mail reminder)", "/rides/ride-7"),
                l("Rides", "./")
            ]
        );
        // Further away: the weekday and date.
        let c = card(&planned(T0, T0 + 5 * 1440 * MIN), T0, &CET);
        assert_eq!(c.big, "Room opens on Monday 21 December at 18:00");
        // A year later.
        let c = card(&planned(T0, T0 + 365 * 1440 * MIN), T0, &CET);
        assert_eq!(c.big, "Room opens on Thursday 16 December 2027 at 18:00");
    }

    #[test]
    fn live_card_counts_down_on_the_server_clock() {
        let opens = T0 + 12 * MIN + 34_000;
        let r = planned(T0, opens);
        let c = card(&r, T0, &CET);
        assert_eq!(c.phase, Phase::Live);
        assert_eq!(c.big, "Room opens in 12:34");
        assert_eq!(c.small, "Start 18:27 · in 27:34");
        assert_eq!(c.waiting, "3 riders waiting");
        assert_eq!(c.links, vec![l("Cancel", "#cancel"), l("Rides", "./")]);
        // The client's clock is 3 h wrong: the offset puts it right.
        let client = T0 - 3 * 60 * MIN;
        let clock = ServerClock::from_answer(Some(T0), client - 200, client + 200);
        assert_eq!(clock.server_now(client), T0);
        assert_eq!(
            card(&r, clock.server_now(client + 1000), &CET).big,
            "Room opens in 12:33"
        );
        // Exactly an hour before: live.
        assert_eq!(phase(&planned(T0, T0 + 60 * MIN), T0), Phase::Live);
        assert_eq!(phase(&planned(T0, T0 + 60 * MIN + 1), T0), Phase::Far);
        // Past opens_at, still planned: "opening", and the start passed.
        let c = card(&r, opens + 16 * MIN, &CET);
        assert_eq!(
            (c.big.as_str(), c.small.as_str()),
            ("Room opening …", "Start 18:27 · started")
        );
        // The next answers differ by their way: the countdown is steady.
        let near = |ms| ServerClock {
            offset_ms: clock.offset_ms + ms,
        };
        assert_eq!(clock.follow(near(900)), clock);
        assert_eq!(clock.follow(near(-1_001)), near(-1_001));
        // Without the clock the client's own is used.
        assert_eq!(ServerClock::from_answer(None, 5, 9).offset_ms, 0);
    }

    #[test]
    fn countdowns_and_texts() {
        assert_eq!(countdown(754_000), "12:34");
        assert_eq!(countdown(753_001), "12:34");
        assert_eq!(countdown(1), "0:01");
        assert_eq!(countdown(0), "0:00");
        assert_eq!(countdown(-5), "0:00");
        assert_eq!(countdown(3_723_000), "1:02:03");
        assert_eq!(kind_label("group"), "Group ride");
        assert_eq!(kind_label("race"), "Race");
        assert_eq!(kind_label("tt"), "Time trial");
        assert_eq!(kind_label("gran fondo"), "Gran fondo");
        assert_eq!(waiting_text(None), "");
        assert_eq!(waiting_text(Some(0)), "");
        assert_eq!(waiting_text(Some(1)), "1 rider waiting");
        assert_eq!(waiting_text(Some(12)), "12 riders waiting");
        let mut a = RoomAnswer {
            km: Some(7.25),
            ..RoomAnswer::default()
        };
        assert_eq!(about(&a), "7.3 km");
        a.km = Some(9.96);
        assert_eq!(about(&a), "10 km");
        a.km = Some(3.0);
        assert_eq!(about(&a), "3 km");
        assert_eq!(clean("  a\u{7}b \n", 80).as_deref(), Some("ab"));
        assert_eq!(clean(&"x".repeat(100), 10).as_deref(), Some("xxxxxxxxx…"));
        assert_eq!(clean(" \t", 10), None);
        assert_eq!(link("javascript:alert(1)"), None);
        assert_eq!(link("//evil.example/x"), None);
        assert_eq!(link("https://a.example/x y"), None);
        assert_eq!(link("http://a.example/"), None);
        assert_eq!(link("/rides/r").as_deref(), Some("/rides/r"));
    }

    #[test]
    fn poll_schedule_and_its_jitter() {
        let at = |rem: i64, j: f64| poll_delay_ms(&planned(T0, T0 + rem), T0, j).unwrap();
        // Far: once, at opens − 1 h, spread over 30 s.
        assert_eq!(at(3 * 60 * MIN, 0.0), 2 * 60 * MIN as u64);
        assert_eq!(at(3 * 60 * MIN, 0.999_999), 2 * 60 * MIN as u64 + 30_000);
        // Live: 27 – 33 s.
        assert_eq!(at(30 * MIN, 0.0), 27_000);
        assert_eq!(at(30 * MIN, 0.5), 30_000);
        assert_eq!(at(30 * MIN, 0.999_999), 33_000);
        // Not past the last minute's start, which is not everybody's same
        // second.
        assert_eq!(at(70_000, 0.0), 10_000);
        assert_eq!(at(70_000, 0.5), 12_500);
        assert_eq!(at(60_500, 0.0), 1_000);
        assert_eq!(at(60_500, 0.999_999), 5_500);
        // The last minute and two after: 1.5 – 2.5 s.
        for rem in [60_000, 30_000, 1, 0, -60_000, -119_999] {
            for j in [0.0, 0.3, 0.999_999] {
                let d = at(rem, j);
                assert!((1_500..=2_500).contains(&d), "{rem} {j}: {d}");
            }
        }
        // Later still planned: 9 – 11 s.
        assert_eq!(at(-120_000, 0.5), 10_000);
        assert!((9_000..=11_000).contains(&at(-10 * MIN, 0.0)));
        // A bad jitter is the middle; out-of-range jitter is clamped.
        assert_eq!(at(30 * MIN, f64::NAN), 30_000);
        assert_eq!(at(30 * MIN, 7.0), 33_000);
        // No polls in the end states, while joining or after a failure.
        assert_eq!(poll_delay_ms(&Reply::Open, T0, 0.5), None);
        assert_eq!(
            poll_delay_ms(&Reply::Unreachable("x".into()), T0, 0.5),
            None
        );
        let ended = Reply::from_http(404, r#"{"state":"ended"}"#, "r");
        assert_eq!(poll_delay_ms(&ended, T0, 0.5), None);
        assert_eq!(
            poll_delay_ms(&Reply::from_http(404, "no such room", "r"), T0, 0.5),
            None
        );
        // Planned without opens_at: every 30 s.
        let open_unknown = Reply::from_http(404, r#"{"state":"planned"}"#, "r");
        assert_eq!(poll_delay_ms(&open_unknown, T0, 0.5), Some(30_000));
        assert_eq!(
            card(&open_unknown, T0, &CET).big,
            "The room is not open yet"
        );
    }

    #[test]
    fn poll_urls_and_tokens() {
        assert!(valid_token("aZ09_-"));
        assert!(!valid_token(""));
        assert!(!valid_token(&"a".repeat(33)));
        assert!(!valid_token("a b"));
        let j = "https://ocw.example/join.json";
        assert_eq!(
            poll_url(j, "ride-7", Some("tok_1")),
            format!("{j}?room=ride-7&wait=tok_1")
        );
        assert_eq!(
            poll_url(j, "ride 7/ä", None),
            format!("{j}?room=ride%207%2F%C3%A4")
        );
        assert_eq!(
            poll_url(&format!("{j}?x=1"), "r", Some("bad token")),
            format!("{j}?x=1&room=r")
        );
        assert_eq!(poll_url(j, "main", Some("t")), j);
    }

    /// The cases shared with the page's copy (`apps/web/web/ocw-room-wait.js`,
    /// checked by `scripts/test_web_scripts.py` with Node): each case's
    /// answer, clocks and jitter give the card and the poll delay written in
    /// the file. `OCW_BLESS_ROOM_WAIT=1` writes the Rust results into it.
    #[test]
    fn shared_cases_match_the_page() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/src/room_wait_cases.json");
        let text = std::fs::read_to_string(path).unwrap();
        let mut file: Value = serde_json::from_str(&text).unwrap();
        let bless = std::env::var("OCW_BLESS_ROOM_WAIT").is_ok_and(|v| v == "1");
        let mut bad = Vec::new();
        for case in file["cases"].as_array_mut().unwrap() {
            let input = &case["in"];
            let reply = match input.get("error").and_then(Value::as_str) {
                Some(e) => Reply::network_error(e),
                None => Reply::from_http(
                    input["status"].as_u64().unwrap() as u16,
                    input["body"].as_str().unwrap(),
                    input["room"].as_str().unwrap(),
                ),
            };
            let server_now = match &reply {
                Reply::Room(a) => ServerClock::from_answer(
                    a.now,
                    input["sent"].as_i64().unwrap(),
                    input["received"].as_i64().unwrap(),
                ),
                _ => ServerClock::default(),
            }
            .server_now(input["client_now"].as_i64().unwrap());
            let tz = input["tz_min"].as_i64().unwrap() as i32;
            let c = card(&reply, server_now, &move |_| tz);
            let out = json!({
                "server_now": server_now,
                "card": serde_json::to_value(&c).unwrap(),
                "poll_ms": poll_delay_ms(&reply, server_now, input["jitter"].as_f64().unwrap()),
            });
            if bless {
                case["out"] = out;
            } else if case["out"] != out {
                bad.push(format!(
                    "{}: want {}\n got {}",
                    case["name"], case["out"], out
                ));
            }
        }
        if bless {
            std::fs::write(path, serde_json::to_string_pretty(&file).unwrap() + "\n").unwrap();
        }
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }
}
