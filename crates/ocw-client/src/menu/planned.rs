//! The start room's *Planned rides* (spec 3.2.8 stage 7): the rides the
//! public server has planned, for the page, a ride's card, a day of the
//! month, the row of the room's list and the calendar on the wall.
//! Bevy-free, the same for both apps; the fetches are `ocw_ui::planned`'s.
//!
//! **Waiting for a ride's room (stage 8):** from an hour before the room opens
//! the ride's open card counts down and joins by itself, by the rules of
//! [`crate::room_wait`], as the browser's waiting page. [`Planned::watch`]
//! is told each frame which card is open; only that one waits.
//!
//! What the server sends of a ride: its name and its start, and its world,
//! route, length, climb and kind. What it leaves out is left out here. When
//! the ride's room opens is asked for the ride whose card is seen (its join
//! info); that it is open now, the list of open rooms says
//! ([`super::open_rooms`]).

use std::collections::{BTreeMap, HashMap};

use ocw_render::hud::Units;
use ocw_render::menu::{LIST_SECOND_CHARS, RowIcon};
use ocw_render::wall_calendar::{Day, NEXT_RIDES, NextRide, Sheet};
use ocw_sky::UnixMs;
use ocw_sky::calendar::{MONTHS, from_day_number, month_grid};
use serde_json::Value;

use super::open_rooms::{self, OpenRooms, RowLook, cut, fact, key_of};
use super::pages::{Activate, Page, Row, open_row};
use super::planned_file::{self, Entry};
use super::planned_time::{LocalZone, day_text};
use super::rooms::join_there;
use crate::room_wait::{self, Phase, Reply, RoomAnswer, RoomState, countdown, kind_label};

#[path = "planned_subs.rs"]
mod subs;
pub use subs::{
    Around, END_S, JOIN_RIDE_COMMAND, Line, SUBSCRIBE, SUBSCRIBE_COMMAND, UNSUBSCRIBE,
    subscribe_line,
};

/// The console line that asks the server for its planned rides now.
pub const ASK_COMMAND: &str = "planned.ask";
/// The console line that saves a ride's calendar file (`planned.file KEY`).
pub const FILE_COMMAND: &str = "planned.file";
/// The console line that lets the open card join by itself, or not
/// (`planned.wait on|off`).
pub const WAIT_COMMAND: &str = "planned.wait";
/// The labels of the rows that run it.
pub const DO_NOT_JOIN: &str = "Do not join";
pub const DO_JOIN: &str = "Join when it opens";
/// The room is open: the card says so this long before it joins (s), so that
/// the rider sees it coming and can still stop it.
pub const JOIN_AFTER_S: f64 = 3.0;
/// A room found open this long after the ride's start is not joined by itself
/// (ms): the computer slept, nobody waits any more.
const TOO_LATE_MS: i64 = 10 * 60_000;
/// The room is still not open this long after its time (ms): the card does
/// not say "Opening …" any more.
const LATE_MS: i64 = 5 * 60_000;
/// So many answers in a row that know nothing of the ride (a proxy's error,
/// a server that has just started) do not end the wait of the open card.
const ODD_ANSWERS: u32 = 2;
/// Characters of a reason the server gives.
const REASON_CHARS: usize = 90;
/// The label of the row that saves the calendar file.
pub const TO_CALENDAR: &str = "Add to my calendar";
pub const CHOOSE_DAY: &str = "Choose a day";
const TITLE_CHARS: usize = 40;
/// The rides taken from one answer.
const MOST_RIDES: usize = 500;
/// A list longer than this has *Choose a day* before the rides, not behind
/// its pages.
const SHORT_LIST: usize = 5;
/// A ride without an open room that began this long ago is over (ms).
const OVER_MS: i64 = 12 * 3_600_000;
/// Rides that left the list and are still known by name (an open card).
const GONE_KEPT: usize = 32;
/// Characters of the longest name on the wall.
const WALL_NAME_CHARS: usize = 18;
/// Characters of a line of a card.
const CARD_CHARS: usize = 31;

/// What is known of the server's rides.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Known {
    /// `net.public_server` is off: nobody is asked.
    Off,
    /// Asked, no answer yet.
    #[default]
    Asking,
    Here,
    /// The last try had no answer, or none that can be read.
    Offline,
    /// The server answers, but has no planned rides to give (an older one).
    NoCalendar,
}

/// What the server says of a ride's route.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// Nothing.
    Unsaid,
    Free,
    Named(String),
}

/// A planned ride.
#[derive(Debug, Clone, PartialEq)]
pub struct Ride {
    /// The server's number of it.
    pub id: String,
    /// Which card is its ([`Page::PlannedRide`]).
    pub key: u32,
    pub title: String,
    pub starts: UnixMs,
    /// Its room's id.
    pub room: String,
    pub world: String,
    pub route: Route,
    pub km: Option<f64>,
    pub climb_m: Option<f64>,
    pub kind: String,
    /// The start it had before the server moved it.
    pub was: Option<UnixMs>,
}

/// What its room's own answers said ([`Planned::room_said`]).
#[derive(Debug, Clone, Default, PartialEq)]
struct RoomSaid {
    /// The last word on the ride.
    of: Option<RoomAnswer>,
    /// The last answer: the room is open (`true`: and full).
    open: Option<bool>,
    /// The last question had no answer, or an odd one.
    lost: bool,
    /// The odd answers since the last good one ([`ODD_ANSWERS`]).
    odd: u32,
}

/// The open card that waits for its ride's room.
#[derive(Debug, Clone, Default, PartialEq)]
struct Wait {
    key: u32,
    /// The server said "planned" while this card was open.
    told: bool,
    /// The rider wants to press *Join* alone.
    stopped: bool,
    /// It counts down (and joins unless `stopped`).
    counting: bool,
    /// The room is open since (the app's s), and the seconds left.
    open_s: Option<f64>,
    left: u32,
    /// The ride began [`TOO_LATE_MS`] ago: nothing is promised any more.
    late: bool,
    /// It has joined, or will not any more.
    done: bool,
}

/// A calendar file: of which ride, the start it was made for, and where it is
/// or why it is not.
#[derive(Debug, Clone, PartialEq)]
struct Filed {
    key: u32,
    starts: UnixMs,
    went: Result<String, String>,
}

/// The planned rides as last answered, and what is needed to say them.
#[derive(Debug, Clone, Default)]
pub struct Planned {
    pub known: Known,
    /// Its answer could not be read.
    unreadable: bool,
    /// When the server answered last.
    seen: Option<UnixMs>,
    /// *Try again* was chosen and is not answered yet.
    trying: bool,
    rides: Vec<Ride>,
    gone: Vec<Ride>,
    said: HashMap<u32, RoomSaid>,
    wait: Option<Wait>,
    /// The time now, to the second: only while a card is open.
    clock: UnixMs,
    /// What *Add to my calendar* did last.
    filed: Option<Filed>,
    /// The rides subscribed to (stage 9), the one whose line shows, and what
    /// it says at its end.
    subs: Vec<subs::Subscription>,
    shown: Option<u32>,
    ending: Option<subs::Ending>,
    /// The app can remember subscriptions, and says when a room opens
    /// (`display.ride_messages`).
    pub can_subscribe: bool,
    pub tells: bool,
    /// The time now, to the minute.
    pub now: UnixMs,
    pub zone: LocalZone,
    pub units: Units,
    /// The app can save a calendar file.
    pub can_file: bool,
    /// The rooms open now ([`Planned::set_rooms`]).
    pub rooms: OpenRooms,
}

/// The rides of an answer; what cannot be read of one is left out, one
/// without a number or a start is none.
pub fn parse(text: &str) -> Result<Vec<Ride>, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("not JSON: {e}"))?;
    let list = v.as_array().ok_or("not a list of rides")?;
    let mut out: Vec<Ride> = Vec::new();
    for r in list.iter().filter_map(Ride::of) {
        if out.len() >= MOST_RIDES {
            break;
        }
        if !out.iter().any(|o| o.key == r.key) {
            out.push(r);
        }
    }
    if out.is_empty() && !list.is_empty() {
        return Err("none of its rides can be read".into());
    }
    Ok(out)
}

impl Ride {
    fn of(v: &Value) -> Option<Self> {
        use ocw_render::font::readable;
        let words = |k: &str| v.get(k).and_then(Value::as_str).map(readable);
        let number = |k: &str, max: f64| {
            let x = v.get(k)?.as_f64()?;
            (x > 0.0 && x < max).then_some(x)
        };
        let id = v.get("id")?.as_i64().filter(|i| *i >= 0)?.to_string();
        // Unix seconds, in this century.
        let starts = v.get("starts_at")?.as_i64()?;
        let starts = (946_684_800..4_102_444_800)
            .contains(&starts)
            .then(|| starts * 1000)?;
        let room = v
            .get("join")
            .and_then(Value::as_str)
            .and_then(room_of)
            .unwrap_or_else(|| format!("ride-{id}"));
        let world = words("world").filter(|w| !w.contains(['/', '#']));
        let route = match v.get("route") {
            None => Route::Unsaid,
            Some(Value::Null) => Route::Free,
            Some(r) => match r.as_str().map(readable) {
                Some(r) if !r.is_empty() => Route::Named(r),
                _ => Route::Unsaid,
            },
        };
        Some(Self {
            key: key_of(&id),
            title: words("title")
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| format!("Ride {id}")),
            starts,
            room,
            world: world.unwrap_or_default(),
            route,
            km: number("km", 5_000.0),
            climb_m: number("climb_m", 50_000.0),
            // (One line of the card.)
            kind: words("kind")
                .map(|k| cut(&kind_label(&k), CARD_CHARS - 8))
                .unwrap_or_default(),
            was: None,
            id,
        })
    }
}

/// The room in the server's path into its browser app.
fn room_of(join: &str) -> Option<String> {
    let query = join.split_once('?')?.1;
    let room = query.split('&').find_map(|p| p.strip_prefix("room="))?;
    ocw_protocol::join::check_room_id(room)
        .is_ok()
        .then(|| room.to_owned())
}

/// Where the rides of the server with this join info are listed.
pub fn rides_url(join_info: &str) -> Option<String> {
    let base = join_info.split(['?', '#']).next()?;
    let (dir, _) = base.rsplit_once('/')?;
    dir.contains("://").then(|| format!("{dir}/id/rides.json"))
}

/// The calendar file of ride `id` there.
pub fn file_url(join_info: &str, id: &str) -> Option<String> {
    let list = rides_url(join_info)?;
    Some(list.replace("/rides.json", &format!("/rides/{id}.ics")))
}

impl Planned {
    /// The server's answer.
    pub fn update(&mut self, rides: Vec<Ride>) {
        let old = std::mem::take(&mut self.rides);
        self.rides = rides;
        for r in &mut self.rides {
            if let Some(o) = old.iter().chain(&self.gone).find(|o| o.key == r.key) {
                r.was = if o.starts == r.starts {
                    o.was
                } else {
                    // (What its room said was of the old start.)
                    self.said.remove(&r.key);
                    Some(o.starts)
                };
            }
        }
        let rides = &self.rides;
        self.gone.extend(old);
        self.gone.retain(|g| !rides.iter().any(|r| r.key == g.key));
        let more = self.gone.len().saturating_sub(GONE_KEPT);
        self.gone.drain(..more);
        self.seen = Some(self.now);
        (self.trying, self.unreadable) = (false, false);
        self.known = Known::Here;
        self.subs_listed();
        self.sort();
    }

    /// A list of an earlier run, answered at `seen`: shown until the server
    /// answers.
    pub fn kept(&mut self, rides: Vec<Ride>, seen: UnixMs) {
        self.rides = rides;
        self.seen = Some(seen);
        self.sort();
    }

    /// The server did not answer (`unreadable`: not with a list): what was
    /// known stays, greyed.
    pub fn no_answer(&mut self, unreadable: bool) {
        self.trying = false;
        self.unreadable = unreadable;
        if self.known != Known::Off {
            self.known = Known::Offline;
        }
    }

    /// The server has no such list.
    pub fn no_calendar(&mut self) {
        self.trying = false;
        self.known = Known::NoCalendar;
        self.rides.clear();
    }

    /// The rider asks again ([`ASK_COMMAND`]).
    pub fn try_again(&mut self) {
        self.trying = self.known == Known::Offline;
    }

    /// Another server, or none: nothing is known.
    pub fn reset(&mut self, on: bool) {
        self.known = if on { Known::Asking } else { Known::Off };
        (self.trying, self.unreadable) = (false, false);
        self.seen = None;
        self.rides.clear();
        self.gone.clear();
        self.said.clear();
        self.wait = None;
        self.filed = None;
        self.subs.clear();
        (self.shown, self.ending) = (None, None);
    }

    /// The minute, the rooms or the rides changed: the subscribed ones first,
    /// then soonest first, those that have begun and whose room is known to be
    /// closed at the end, long past ones not at all.
    pub fn sort(&mut self) {
        let (now, rooms, subs) = (self.now, &self.rooms, &self.subs);
        let mine = |r: &Ride| subs.iter().any(|s| s.is(r.key));
        self.rides
            .retain(|r| now - r.starts < OVER_MS || is_open(rooms, &r.room));
        self.rides.sort_by_cached_key(|r| {
            let shut = is_shut(rooms, r, now);
            (shut, !mine(r), r.starts, r.title.clone())
        });
    }

    /// The list of open rooms was answered.
    pub fn set_rooms(&mut self, rooms: OpenRooms) {
        let of = |rooms: &OpenRooms, r: &Ride| is_open(rooms, &r.room);
        // One that was in the list and has left it is closed, whatever its
        // own answer said before.
        let closed: Vec<u32> = (self.rides.iter().chain(&self.gone))
            .filter(|r| {
                rooms.known == open_rooms::Known::Here && of(&self.rooms, r) && !of(&rooms, r)
            })
            .map(|r| r.key)
            .collect();
        for k in closed {
            if let Some(s) = self.said.get_mut(&k) {
                s.open = None;
            }
        }
        self.rooms = rooms;
    }

    /// What the join info of the ride's room said ([`Self::room_wanted`]);
    /// `full`: of an open one.
    pub fn room_said(&mut self, key: u32, reply: &Reply, full: bool) {
        self.sub_said(key, reply, full);
        let waiting = self.waiting(key).is_some();
        let s = self.said.entry(key).or_default();
        (s.open, s.lost) = (None, false);
        let was = s.of.as_ref().and_then(|a| a.state);
        if let Reply::Room(a) = reply
            && a.state.unwrap_or(RoomState::Unknown) == RoomState::Unknown
            && was == Some(RoomState::Planned)
            && waiting
            && s.odd < ODD_ANSWERS
        {
            s.odd += 1;
            s.lost = true;
            return;
        }
        s.odd = 0;
        match reply {
            Reply::Open => s.open = Some(full),
            // (What was known of the ride stays.)
            Reply::Unreachable(_) => s.lost = true,
            Reply::Room(a) => {
                s.of = Some((**a).clone());
                let planned = a.state == Some(RoomState::Planned);
                if let Some(w) = self.wait.as_mut().filter(|w| w.key == key) {
                    w.told |= planned;
                }
            }
        }
    }

    /// Whether its room was asked for since the ride was last moved.
    pub fn has_said(&self, key: u32) -> bool {
        self.said.contains_key(&key)
    }

    /// The room of this card, while the server can say when it opens, or why
    /// its ride has left the list. (Also while the list of rides does not
    /// come: its room may still open.)
    pub fn room_wanted(&self, key: u32) -> Option<&str> {
        let (r, there) = self.find(key)?;
        ((there || self.ended(key).is_none())
            && self.known != Known::Off
            && (!is_open(&self.rooms, &r.room) || self.wants_its_word()))
        .then_some(r.room.as_str())
    }

    /// The server's last word on the ride, for the start it has in the list.
    fn answer(&self, key: u32) -> Option<&RoomAnswer> {
        self.said.get(&key)?.of.as_ref()
    }

    /// The room's answer and the list say different starts: the ride is just
    /// being moved, one of them is old.
    pub fn disagrees(&self, key: u32) -> bool {
        let s = |ms: UnixMs| ms.div_euclid(1000);
        let said = self.answer(key).and_then(|a| a.starts_at);
        (self.find(key).zip(said)).is_some_and(|((r, _), at)| s(at) != s(r.starts))
    }

    /// Where the ride is on its way to an open room; `None`: nothing is known
    /// of that, or it will not open.
    fn phase(&self, key: u32) -> Option<Phase> {
        let a = self.answer(key)?;
        let (_, there) = self.find(key)?;
        let reply = Reply::Room(Box::new(a.clone()));
        let now = if self.wait.is_some() {
            self.clock
        } else {
            self.now
        };
        let p = room_wait::phase(&reply, now);
        (there && !self.disagrees(key) && p.waits()).then_some(p)
    }

    /// When to ask for its room again (ms), as the browser's page does
    /// ([`room_wait::poll_delay_ms`]; `jitter` 0 – 1), but at least once a
    /// minute: a ride that is moved or cancelled says so on its open card.
    /// A card that is only seen beside the list is asked for once a minute.
    pub fn ask_again_ms(&self, key: u32, server_ms: UnixMs, jitter: f64) -> u64 {
        let minute = (60_000.0 * (0.9 + 0.2 * jitter.clamp(0.0, 1.0))) as u64;
        let open = self.said.get(&key).is_some_and(|s| s.open.is_some());
        let late = self.wait.as_ref().is_some_and(|w| w.late);
        if !self.waits(key) || open || late {
            return minute;
        }
        if self.disagrees(key) {
            return minute / 6;
        }
        let reply = self.answer(key).cloned().map(Box::new).map(Reply::Room);
        reply
            .and_then(|r| room_wait::poll_delay_ms(&r, server_ms, jitter))
            .map_or(minute, |d| d.min(minute))
    }

    /// Whether the card `key` is the open one.
    fn waits(&self, key: u32) -> bool {
        self.wait.as_ref().is_some_and(|w| w.key == key)
    }

    /// The open card's wait while it counts down or is about to join.
    fn waiting(&self, key: u32) -> Option<&Wait> {
        (self.wait.as_ref())
            .filter(|w| w.key == key && !w.done && (w.counting || w.open_s.is_some()))
    }

    /// Whether the rider is one of those who wait for the room of `key`: the
    /// server counts them.
    pub fn counts_me(&self, key: u32) -> bool {
        self.wait
            .as_ref()
            .is_some_and(|w| w.key == key && !w.stopped && !w.late && !w.done)
    }

    /// Each frame: the card on the screen (`None`: none, or not in the start
    /// room), the server's time and the app's (s). Whether that card is to join
    /// its room now ([`Self::join_now`]). Only after it has counted down,
    /// never into a full room.
    pub fn watch(&mut self, card: Option<u32>, server_ms: UnixMs, app_s: f64) -> bool {
        let Some(key) = card else {
            self.wait = None;
            return false;
        };
        if !self.waits(key) {
            self.wait = Some(Wait {
                key,
                ..Wait::default()
            });
        }
        self.clock = server_ms - server_ms.rem_euclid(1000);
        let live = self.phase(key) == Some(Phase::Live);
        // (Not if either of the two answers calls it full: one may be old.)
        let says_full = self.said.get(&key).and_then(|s| s.open) == Some(true);
        let (open, can) = (self.open_now(key), self.can_join(key) && !says_full);
        let starts = self.find(key).map_or(0, |(r, _)| r.starts);
        let Some(w) = self.wait.as_mut() else {
            return false;
        };
        if w.done {
            return false;
        }
        if !open {
            w.open_s = None;
            w.late = server_ms >= starts + TOO_LATE_MS;
            w.counting = w.told && live && !w.late;
            return false;
        }
        let since = match w.open_s {
            Some(t) => t,
            None if w.counting && server_ms < starts + TOO_LATE_MS => app_s,
            // It was open before, or nobody waited.
            None => {
                w.done = true;
                return false;
            }
        };
        if w.stopped || !can {
            w.done = true;
            return false;
        }
        let left = JOIN_AFTER_S - (app_s - since);
        (w.counting, w.open_s, w.left) = (false, Some(since), left.ceil().max(1.0) as u32);
        // (To the millisecond: the frame does not hang on a rounding.)
        left < 0.001
    }

    /// The open card joins, once for each time it is opened: from now on
    /// *Join* is its first row. `false`: it does not join after all.
    pub fn join_now(&mut self) -> bool {
        let Some(key) = self.wait.as_ref().map(|w| w.key) else {
            return false;
        };
        let can = self.can_join(key);
        let w = self.wait.as_mut().filter(|w| !w.done && !w.stopped);
        let Some(w) = w.filter(|w| can && w.open_s.is_some()) else {
            return false;
        };
        w.done = true;
        true
    }

    /// The open card is about to join by the list of open rooms alone, which
    /// may be a minute old: its room is asked at once whether it is full.
    pub fn wants_its_word(&self) -> bool {
        self.wait.as_ref().is_some_and(|w| {
            let said = self.said.get(&w.key).and_then(|s| s.open);
            !w.done && w.open_s.is_some() && said.is_none()
        })
    }

    /// [`WAIT_COMMAND`]: whether the open card joins by itself.
    pub fn join_by_itself(&mut self, on: bool) -> Result<(), &'static str> {
        let w = self.wait.as_mut().filter(|w| !w.done);
        w.ok_or("no open card waits for its ride's room")?.stopped = !on;
        Ok(())
    }

    pub fn rides(&self) -> &[Ride] {
        &self.rides
    }

    /// The ride of a card, and whether it is still planned.
    pub fn find(&self, key: u32) -> Option<(&Ride, bool)> {
        let of = |v: &'_ [Ride]| v.iter().position(|r| r.key == key);
        of(&self.rides)
            .map(|i| (&self.rides[i], true))
            .or_else(|| of(&self.gone).map(|i| (&self.gone[i], false)))
            .or_else(|| self.sub_ride(key).map(|r| (r, false)))
    }

    /// Whether the card `key` has *Join*.
    pub fn can_join(&self, key: u32) -> bool {
        self.open_now(key) && !self.full(key)
    }

    /// Whether its room is open: in the list of open rooms, or by its own
    /// answer, which comes sooner.
    fn open_now(&self, key: u32) -> bool {
        let said = self.said.get(&key).is_some_and(|s| s.open.is_some());
        self.find(key)
            .is_some_and(|(r, _)| said || is_open(&self.rooms, &r.room))
    }

    fn full(&self, key: u32) -> bool {
        let listed = self
            .find(key)
            .and_then(|(r, _)| room_of_rooms(&self.rooms, &r.room));
        match listed {
            Some(o) => o.full,
            None => self.said.get(&key).and_then(|s| s.open) == Some(true),
        }
    }

    /// Why nobody will ride it, as its room said, with the reason it gave.
    fn ended(&self, key: u32) -> Option<String> {
        let a = self.answer(key)?;
        let says = match a.state? {
            RoomState::Cancelled => "This ride is cancelled",
            RoomState::Failed => "Its room could not be opened",
            RoomState::Ended => "This ride is over",
            RoomState::Planned | RoomState::Unknown => return None,
        };
        let why = a.reason.as_deref().map(ocw_render::font::readable);
        let why = why.as_deref().unwrap_or_default().trim();
        let ends = |s: &str| s.ends_with(['.', '!', '?', '…']);
        Some(if why.is_empty() {
            format!("{says}.")
        } else if why.starts_with("This ride") && ends(why) {
            // (The server's own sentence says it all.)
            cut(why, REASON_CHARS)
        } else {
            let why = cut(why, REASON_CHARS);
            let stop = if ends(&why) { "" } else { "." };
            format!("{says}: {why}{stop}")
        })
    }

    /// The day (since 1970-01-01) a ride is on here.
    pub fn day_of(&self, key: u32) -> Option<i64> {
        self.find(key).map(|(r, _)| self.zone.day(r.starts))
    }

    /// The days with rides and how many each has.
    fn days(&self) -> BTreeMap<i64, Vec<&Ride>> {
        let mut out: BTreeMap<i64, Vec<&Ride>> = BTreeMap::new();
        for r in &self.rides {
            out.entry(self.zone.day(r.starts)).or_default().push(r);
        }
        for v in out.values_mut() {
            v.sort_by_key(|r| r.starts);
        }
        out
    }

    /// The rows of the pages.
    pub fn rows(&self, page: Page) -> Vec<Row> {
        let again = || Row::action(open_rooms::TRY_AGAIN, ASK_COMMAND);
        let offline = self.known == Known::Offline;
        let ride = |r: &Ride| {
            open_row(
                &cut(&r.title, open_rooms::NAME_CHARS),
                None,
                Page::PlannedRide(r.key),
            )
        };
        let mut out = Vec::new();
        match page {
            Page::PlannedRides => {
                if offline {
                    out.push(again());
                }
                let choose =
                    (self.days().len() > 1).then(|| open_row(CHOOSE_DAY, None, Page::PlannedDays));
                let long = self.rides.len() > SHORT_LIST;
                out.extend(choose.clone().filter(|_| long));
                out.extend(self.unlisted().chain(&self.rides).map(ride));
                out.extend(choose.filter(|_| !long));
                if self.rides.is_empty() && self.subs.is_empty() {
                    out.push(open_row("Open rooms", None, Page::OpenRooms));
                }
            }
            Page::PlannedDays => {
                let today = self.zone.day(self.now);
                out.extend(self.days().into_keys().filter_map(|d| {
                    let page = Page::PlannedDay(i32::try_from(d).ok()?);
                    Some(open_row(&day_text(d, today), None, page))
                }));
            }
            Page::PlannedDay(d) => {
                let days = self.days();
                out.extend(
                    days.get(&i64::from(d))
                        .into_iter()
                        .flatten()
                        .map(|r| ride(r)),
                );
            }
            Page::PlannedRide(key) => {
                let Some((r, there)) = self.find(key) else {
                    return out;
                };
                if let Some(w) = self.waiting(key) {
                    // (First: one press stops it.)
                    let (label, to) = if w.stopped {
                        (DO_JOIN, "on")
                    } else {
                        (DO_NOT_JOIN, "off")
                    };
                    out.push(Row::action(label, format!("{WAIT_COMMAND} {to}")));
                } else if self.can_join(key) {
                    let mut row = Row::action(open_rooms::JOIN, "");
                    row.confirm = Some(Activate::Run(join_there(&r.room)));
                    out.push(row);
                }
                if offline && !self.can_join(key) {
                    out.push(again());
                }
                out.extend(self.sub_row(key));
                // (Not beside *Try again* on a card that waits: five rows
                // leave no room for the ride's facts.)
                let crowded = offline && self.waiting(key).is_some();
                if there && self.can_file && !crowded && self.ended(key).is_none() {
                    out.push(Row::action(TO_CALENDAR, format!("{FILE_COMMAND} {key}")));
                }
            }
            _ => {}
        }
        out
    }

    /// How far `at` is from now: "in 19 h".
    fn away(&self, at: UnixMs) -> String {
        self.zone.distance(at, self.now)
    }

    /// The second line of a ride's row.
    fn second(&self, r: &Ride, on_its_day: bool) -> String {
        if let Some(who) = room_text(&self.rooms, &r.room) {
            return cut(&who, LIST_SECOND_CHARS);
        }
        let at = if on_its_day {
            self.zone.clock(r.starts)
        } else {
            self.zone.when(r.starts, self.now)
        };
        if r.starts < self.now {
            return format!("started {}", self.away(r.starts));
        }
        let both = format!("{at}, {}", self.away(r.starts));
        if both.chars().count() > LIST_SECOND_CHARS {
            return at;
        }
        both
    }

    /// How `row` of `page` is drawn.
    pub fn look(&self, page: Page, row: &Row) -> RowLook {
        let look = |icon, second: &str| RowLook {
            icon: Some(icon),
            second: second.into(),
            ..RowLook::default()
        };
        match &row.confirm {
            Some(Activate::Open(Page::PlannedRide(key))) => {
                let Some((r, _)) = self.find(*key) else {
                    return RowLook::default();
                };
                let open = is_open(&self.rooms, &r.room);
                let mine = self.is_subscribed(*key);
                let over = self.sub_over(*key);
                let on_its_day = matches!(page, Page::PlannedDay(_));
                RowLook {
                    icon: Some(match (mine, open) {
                        (true, _) => RowIcon::Bell,
                        (_, true) => RowIcon::Door,
                        _ => RowIcon::Calendar,
                    }),
                    second: over.map_or_else(|| self.second(r, on_its_day), str::to_owned),
                    grey: self.known != Known::Here
                        || is_shut(&self.rooms, r, self.now)
                        || over.is_some(),
                    mark: false,
                }
            }
            Some(Activate::Open(Page::PlannedDays)) => {
                look(RowIcon::Calendar, "the days with rides")
            }
            Some(Activate::Open(Page::PlannedDay(d))) => {
                let days = self.days();
                let rides = days.get(&i64::from(*d)).map_or(&[][..], |v| v);
                let first = rides.first().map(|r| self.zone.clock(r.starts));
                let first = first.unwrap_or_default();
                let says = match rides.len() {
                    1 => format!("1 ride, {first}"),
                    n => format!("{n} rides, first {first}"),
                };
                look(RowIcon::Calendar, &says)
            }
            Some(Activate::Open(Page::OpenRooms)) => look(RowIcon::Door, "ride with others now"),
            Some(Activate::Run(_)) => RowLook {
                mark: true,
                ..look(RowIcon::Door, "ride with the others")
            },
            Some(Activate::Command(c)) if c == ASK_COMMAND => {
                look(RowIcon::Again, "ask the server now")
            }
            Some(Activate::Command(c)) if c.starts_with(WAIT_COMMAND) => {
                if row.label == DO_JOIN {
                    look(RowIcon::Door, "by itself")
                } else {
                    look(RowIcon::Door, "stay here, join by hand")
                }
            }
            Some(Activate::Command(c)) if c.starts_with(SUBSCRIBE_COMMAND) => {
                look(RowIcon::Bell, self.sub_row_says(c))
            }
            Some(Activate::Command(_)) => look(RowIcon::Calendar, "saves a calendar file"),
            _ => RowLook::default(),
        }
    }

    /// "your time (CET)".
    fn your_time(&self, at: UnixMs) -> String {
        format!("your time ({})", self.zone.label(at))
    }

    fn last_seen(&self) -> String {
        let why = if self.trying {
            return "Asking the server …".into();
        } else if self.unreadable {
            "The server's answer cannot be read."
        } else {
            "Cannot reach the server."
        };
        match self.seen {
            Some(t) => {
                let at = self.zone.clock_beside(t, self.now, self.now);
                format!("{why} Its list of {at}.")
            }
            None => why.into(),
        }
    }

    /// The line under the title of `page`, the list or a day.
    pub fn page_status(&self, page: Page) -> String {
        match page {
            Page::PlannedDay(d)
                if self.known == Known::Here
                    && !self.rides.is_empty()
                    && !self.days().contains_key(&i64::from(d)) =>
            {
                "No rides on this day any more.".into()
            }
            _ => self.status(),
        }
    }

    /// The line under the title of the list.
    pub fn status(&self) -> String {
        match self.known {
            Known::Off => "The public server is switched off in the settings.".into(),
            Known::Asking => "Asking the server …".into(),
            Known::Offline => self.last_seen(),
            Known::NoCalendar => "This server has no planned rides to show.".into(),
            Known::Here if self.rides.is_empty() && self.subs.is_empty() => {
                "No rides planned yet.".into()
            }
            Known::Here => {
                let t = self.seen.unwrap_or(self.now);
                format!(
                    "Your time ({}), updated {}",
                    self.zone.label(t),
                    self.zone.clock(t)
                )
            }
        }
    }

    /// The title of a day's page: "Sat 2 Jan".
    pub fn day_title(&self, day: i32) -> String {
        day_text(i64::from(day), self.zone.day(self.now))
    }

    /// The title of a ride's card.
    pub fn card_title(&self, key: u32) -> String {
        self.find(key)
            .map_or_else(|| "Ride".into(), |(r, _)| cut(&r.title, TITLE_CHARS))
    }

    /// What a card says over its facts: why it has no *Join*, or that the
    /// server moved the ride.
    pub fn card_status(&self, key: u32) -> String {
        let Some((r, there)) = self.find(key) else {
            return match self.known {
                Known::Here => "This ride is no longer planned.".into(),
                _ => self.status(),
            };
        };
        let join = self.can_join(key);
        if let Some(why) = self.ended(key).filter(|_| !join) {
            return why;
        }
        if self.known == Known::Here && !there && !join {
            return if r.starts < self.now {
                "This ride is over.".into()
            } else {
                "This ride is no longer planned.".into()
            };
        }
        let filed = self.filed(key).filter(|f| f.went.is_ok());
        let new_time = r
            .was
            .filter(|_| r.starts >= self.now)
            .map(|was| format!("New time: it was {}.", self.zone.when(was, self.now)));
        match filed {
            // (In the place of the words below, the card's height stays.)
            Some(f) if f.starts == r.starts => {
                return "Saved. Open it with your calendar.".into();
            }
            Some(_) if new_time.is_some() => return new_time.unwrap_or_default(),
            _ => {}
        }
        if join {
            return String::new();
        }
        if self.known != Known::Here {
            return self.status();
        }
        if let Some(t) = new_time {
            return t;
        }
        if self.open_now(key) {
            return "Its room is full.".into();
        }
        // (The open card that counts down says the rest itself.)
        if self.waiting(key).is_some() {
            return String::new();
        }
        match self.phase(key) {
            Some(Phase::Live) if !self.waits(key) => "Open the card: it joins by itself.".into(),
            Some(Phase::Far) if self.waits(key) => {
                "This card counts down in the last hour, then joins by itself.".into()
            }
            _ if r.starts >= self.now => "You can join when its room is open.".into(),
            _ => match self.rooms.known {
                open_rooms::Known::Here => "Its room is not open.".into(),
                open_rooms::Known::Asking => "Asking if its room is open …".into(),
                _ => "It is not known if its room is open.".into(),
            },
        }
    }

    /// When the ride's room opens, as far as the server said it.
    fn opens(&self, r: &Ride) -> Option<String> {
        if let Some(who) = room_text(&self.rooms, &r.room) {
            return Some(who);
        }
        if let Some(full) = self.said.get(&r.key)?.open {
            let says = if full { "open, but full" } else { "open now" };
            return Some(says.into());
        }
        let a = self.answer(r.key).filter(|a| !a.legacy)?;
        let at = a.opens_at?;
        (at <= r.starts && !self.disagrees(r.key)).then_some(())?;
        let clock = self.zone.clock_beside(at, r.starts, self.now);
        if at > self.now {
            // (The open card counts the seconds itself.)
            if self.waiting(r.key).is_some() {
                return Some(format!("opens {clock}"));
            }
            return Some(format!("opens {clock}, {}", self.away(at)));
        }
        // (Its time has come, and the server still says "planned".)
        (a.state == Some(RoomState::Planned)).then(|| {
            if self.overdue(at) {
                format!("not open yet, due {clock}")
            } else {
                format!("opens {clock}, any moment")
            }
        })
    }

    /// Whether a room that should have opened `at` is long awaited.
    fn overdue(&self, at: UnixMs) -> bool {
        let now = if self.wait.is_some() {
            self.clock
        } else {
            self.now
        };
        now >= at + LATE_MS
    }

    /// The large line of the open card: "Opens in 12:34".
    pub fn big(&self, key: u32) -> Option<String> {
        let w = self.waiting(key)?;
        if w.open_s.is_some() {
            return Some(format!("Joining in {} s", w.left));
        }
        Some(match self.answer(key)?.opens_at {
            Some(at) if at > self.clock => format!("Opens in {}", countdown(at - self.clock)),
            Some(at) if !self.overdue(at) => "Opening …".into(),
            _ => "Not open yet".into(),
        })
    }

    /// The lines under it: what the card will do, and how many wait.
    pub fn wait_text(&self, key: u32) -> Vec<String> {
        let Some(w) = self.waiting(key) else {
            return Vec::new();
        };
        if w.open_s.is_some() {
            return vec!["The room is open.".into()];
        }
        let at = self.answer(key).and_then(|a| a.opens_at);
        let does = match (w.stopped, at.is_none_or(|t| self.overdue(t))) {
            (true, false) => "You join by hand then.",
            (false, false) => "It joins by itself then.",
            (true, true) => "You join by hand once open.",
            (false, true) => "It joins by itself once open.",
        };
        let who = if self.said.get(&key).is_some_and(|s| s.lost) {
            "No answer, trying again …".into()
        } else {
            room_wait::waiting_text(self.answer(key).and_then(|a| a.waiting))
        };
        let lines = [does.to_owned(), who];
        lines.into_iter().filter(|l| !l.is_empty()).collect()
    }

    /// What is known of the ride.
    pub fn card(&self, key: u32) -> Vec<String> {
        let Some((r, there)) = self.find(key) else {
            return Vec::new();
        };
        let away = self.away(r.starts);
        let away = if r.starts < self.now {
            format!("started {away}")
        } else {
            away
        };
        let when = self.zone.when(r.starts, self.now);
        let mut out = vec![fact(
            "Start",
            &format!("{when}, {}, {away}", self.your_time(r.starts)),
        )];
        if let Some(o) = self.opens(r).filter(|_| there && self.ended(key).is_none()) {
            out.push(fact("Room", &o));
        }
        // (Before the facts, whose last ones a small window leaves out.)
        match self.filed(key).map(|f| (f.starts, &f.went)) {
            Some((t, Ok(_))) if there && t != r.starts => {
                out.push("Add it again for the new time.".into());
            }
            Some((_, Ok(path))) => {
                // (Of a very long one the end: the file and its folder.)
                let mut path: Vec<char> = path.chars().collect();
                if path.len() > 2 * CARD_CHARS {
                    path.drain(..=path.len() - 2 * CARD_CHARS);
                    path.insert(0, '…');
                }
                let lines = path.chunks(CARD_CHARS);
                out.extend(lines.map(|c| c.iter().collect::<String>()));
            }
            Some((_, Err(e))) => out.push(format!("Not saved: {}", cut(e, 90))),
            None => {}
        }
        if !r.world.is_empty() {
            out.push(fact("Where", &r.world));
        }
        match &r.route {
            Route::Unsaid => {}
            Route::Free => out.push(fact("Ride", "a free ride, any road")),
            Route::Named(n) => out.push(fact("Route", n)),
        }
        if let Some(l) = self.length(r) {
            out.push(fact("Length", &l));
        }
        if !r.kind.is_empty() {
            out.push(fact("Kind", &r.kind));
        }
        out
    }

    /// "13.3 km, 1148 m up".
    fn length(&self, r: &Ride) -> Option<String> {
        let km = r.km.map(|km| self.units.distance_text(km * 1000.0, 1));
        let up = r
            .climb_m
            .map(|m| format!("{} up", self.units.height_text(m)));
        let parts: Vec<String> = km.into_iter().chain(up).collect();
        (!parts.is_empty()).then(|| parts.join(", "))
    }

    /// The app's own calendar file of the ride: its name and its text.
    pub fn own_file(&self, key: u32, host: &str) -> Option<(String, String)> {
        let (r, _) = self.find(key)?;
        let mut about = Vec::new();
        for (name, says) in [
            ("Where", (!r.world.is_empty()).then(|| r.world.clone())),
            (
                "Route",
                match &r.route {
                    Route::Named(n) => Some(n.clone()),
                    Route::Free => Some("a free ride, any road".into()),
                    Route::Unsaid => None,
                },
            ),
            ("Length", self.length(r)),
            ("Kind", (!r.kind.is_empty()).then(|| r.kind.clone())),
        ] {
            about.extend(says.map(|s| format!("{name}: {s}")));
        }
        about.push("Join it in Open Cycling World: Planned rides.".into());
        let text = planned_file::file(&Entry {
            id: &r.id,
            title: &r.title,
            starts: r.starts,
            about,
            host,
            now: self.now,
        });
        Some((planned_file::file_name(&r.id), text))
    }

    /// The calendar file of a ride, for its start `starts`, was saved (as the
    /// rider sees the path) or not.
    pub fn file_went(&mut self, key: u32, starts: UnixMs, went: Result<String, String>) {
        self.filed = Some(Filed { key, starts, went });
    }

    fn filed(&self, key: u32) -> Option<&Filed> {
        self.filed.as_ref().filter(|f| f.key == key)
    }

    /// Its card was closed: the next one does not say where a file went.
    pub fn forget_filed(&mut self) {
        self.filed = None;
    }

    pub fn has_filed(&self) -> bool {
        self.filed.is_some()
    }

    /// The second line of *Planned rides* in the room's list.
    pub fn summary(&self) -> String {
        match self.known {
            Known::Off => "public server is off".into(),
            Known::Offline => "server not reached".into(),
            Known::NoCalendar => "none on this server".into(),
            Known::Asking if self.rides.is_empty() => "asking the server …".into(),
            // (Said until the rider has seen its card or the list.)
            Known::Here if self.subs.iter().any(|s| s.is_news(self)) => {
                "a ride of yours is off".into()
            }
            Known::Asking | Known::Here => match self.next().first() {
                Some(r) if self.can_join(r.key) => "open now: join it".into(),
                Some(r) if is_open(&self.rooms, &r.room) => "open now, but full".into(),
                Some(r) => format!("next: {}", self.zone.when(r.starts, self.now)),
                // One that has begun, while it is not known if its room is
                // open.
                None => match self
                    .rides
                    .iter()
                    .filter(|r| !is_shut(&self.rooms, r, self.now))
                    .max_by_key(|r| r.starts)
                {
                    Some(r) => format!("started {}", self.away(r.starts)),
                    None => "none planned".into(),
                },
            },
        }
    }

    /// The rides that can still be ridden, soonest first, whether subscribed
    /// to or not.
    fn next(&self) -> Vec<&Ride> {
        let ahead = |r: &&Ride| r.starts >= self.now || is_open(&self.rooms, &r.room);
        let mut out: Vec<&Ride> = self.rides.iter().filter(ahead).collect();
        out.sort_by_key(|r| r.starts);
        out
    }

    /// The month (year, month) the calendar shows for a day, moved by
    /// `shift` months.
    pub fn month(&self, day: Option<i64>, shift: i32) -> (i32, u32) {
        let d = from_day_number(day.unwrap_or_else(|| self.zone.day(self.now)));
        let m = d.0 * 12 + d.1 as i32 - 1 + shift;
        (m.div_euclid(12), m.rem_euclid(12) as u32 + 1)
    }

    /// How far the calendar's months go beside the page (first, last): from
    /// today's to the last ride's.
    pub fn months(&self) -> ((i32, u32), (i32, u32)) {
        let days = self.days();
        let first = days.keys().next().copied();
        let last = days.keys().next_back().copied();
        let now = self.month(None, 0);
        (now.min(self.month(first, 0)), now.max(self.month(last, 0)))
    }

    /// The calendar on the wall: `month` beside the page (its days large), or
    /// else this month with the next rides (without any it is large too).
    pub fn sheet(&self, beside: Option<(i32, u32)>) -> Sheet {
        let (y, m) = beside.unwrap_or_else(|| self.month(None, 0));
        let today = self.zone.day(self.now);
        let days = self.days();
        let grid = month_grid(y, m);
        let weeks = 1 + grid.iter().rposition(|d| d.1 == m).unwrap_or(41) / 7;
        let cells = grid[..weeks * 7]
            .iter()
            .map(|d| {
                let n = ocw_sky::calendar::day_number(*d);
                let rides = days.get(&n).map_or(&[][..], |v| v);
                Day {
                    number: d.2,
                    day: n,
                    inside: d.1 == m,
                    today: n == today,
                    first: rides
                        .first()
                        .map(|r| self.zone.clock(r.starts))
                        .unwrap_or_default(),
                    rides: rides.len(),
                    mine: rides.iter().any(|r| self.is_subscribed(r.key)),
                }
            })
            .collect();
        let mut out = Sheet {
            title: format!("{} {y}", MONTHS[(m - 1) as usize]),
            days: cells,
            ..Sheet::default()
        };
        if beside.is_some() {
            let (first, last) = self.months();
            out.arrows = ((y, m) > first, (y, m) < last);
            return out;
        }
        out.next = self
            .next()
            .into_iter()
            .take(NEXT_RIDES)
            .map(|r| {
                let open = is_open(&self.rooms, &r.room);
                NextRide {
                    when: if open {
                        "open now".into()
                    } else {
                        self.zone.when(r.starts, self.now)
                    },
                    name: cut(&r.title, WALL_NAME_CHARS),
                    open,
                    mine: self.is_subscribed(r.key),
                }
            })
            .collect();
        if self.known == Known::Offline && !out.next.is_empty() {
            out.note = "server not reached".into();
        }
        out
    }
}

fn room_of_rooms<'a>(rooms: &'a OpenRooms, id: &str) -> Option<&'a open_rooms::Room> {
    (rooms.known == open_rooms::Known::Here)
        .then(|| rooms.rooms().iter().find(|r| r.id == id))
        .flatten()
}

/// Whether the ride has begun and its room is known not to be open.
fn is_shut(rooms: &OpenRooms, r: &Ride, now: UnixMs) -> bool {
    r.starts < now && rooms.known == open_rooms::Known::Here && !is_open(rooms, &r.room)
}

fn is_open(rooms: &OpenRooms, id: &str) -> bool {
    room_of_rooms(rooms, id).is_some()
}

/// "open now, 3 riders", if it is open.
fn room_text(rooms: &OpenRooms, id: &str) -> Option<String> {
    let r = room_of_rooms(rooms, id)?;
    Some(match (r.full, r.riders) {
        (true, _) => "open, but full".into(),
        (_, None) => "open now".into(),
        (_, Some(0)) => "open now, be the first".into(),
        (_, Some(1)) => "open now, 1 rider".into(),
        (_, Some(n)) => format!("open now, {} riders", n.min(999)),
    })
}

/// Whether `page` is one of the planned rides'.
pub fn is_page(page: Page) -> bool {
    matches!(
        page,
        Page::PlannedRides | Page::PlannedDays | Page::PlannedDay(_) | Page::PlannedRide(_)
    )
}

#[cfg(test)]
#[path = "planned_tests.rs"]
mod tests;
