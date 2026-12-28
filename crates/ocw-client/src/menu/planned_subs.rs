//! Subscribed rides (spec 3.2.8 stage 9): *Subscribe* on a planned ride's
//! card, remembered on this device per server, and the line that says with a
//! *Join* that the room of such a ride is open, wherever the rider is.
//!
//! The line needs its own word of the room ([`Planned::subscribed_ask`]):
//! nothing else is asked in a ride. It comes once for each opening, says when
//! the room is full, the ride is moved, over or cancelled, and goes. A ride
//! that is no longer planned is said in the list and on its card until the
//! rider has seen it; then the subscription goes.

use ocw_sky::UnixMs;
use serde_json::{Value, json};

use super::*;

/// The console line behind *Subscribe* and *Unsubscribe* (`planned.subscribe
/// KEY on|off`).
pub const SUBSCRIBE_COMMAND: &str = "planned.subscribe";
/// The console line that joins the open room of a planned ride (`planned.join
/// KEY`): the line's *Join*, after its question in a ride.
pub const JOIN_RIDE_COMMAND: &str = "planned.join";
pub const SUBSCRIBE: &str = "Subscribe";
pub const UNSUBSCRIBE: &str = "Unsubscribe";
/// The most rides a rider subscribes to at one server.
const MOST: usize = 50;
/// A room opens this long before its ride (ms), until the server says when.
const USUAL_MS: i64 = 15 * 60_000;
/// The server is asked for the room from this long before it opens (ms).
const NEAR_MS: i64 = 60 * 60_000;
/// What ends a line is read for this long (s).
pub const END_S: f64 = 8.0;
/// A room opens at most this long before its ride (ms); what is kept or said
/// beyond that is not believed.
const LONGEST_MS: i64 = 40 * 24 * 60 * 60_000;
/// Characters of the ride's name in the line.
const NAME_CHARS: usize = 36;

/// A subscribed ride.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Subscription {
    /// As last known; its start by the last word of the list or the room.
    ride: Ride,
    /// When the room opens, as the server said it.
    opens: Option<UnixMs>,
    /// This opening needs no line any more: put away, or joined.
    away: bool,
    /// The room is open (`true`: and full).
    open: Option<bool>,
    /// Why nobody will ride it, as its room said.
    over: Option<&'static str>,
    /// Lists in a row without it.
    missing: u32,
    /// Answers in a row that know nothing of the open room.
    odd: u32,
    /// The rider saw that it is over.
    seen: bool,
    /// The tone was heard for this opening.
    rang: bool,
}

/// What the line says at its end, since when the rider reads it (the app's s),
/// and until when it makes sense to say it (the server's ms).
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Ending {
    key: u32,
    title: String,
    says: String,
    since_s: Option<f64>,
    until: UnixMs,
}

/// What is around the line now.
#[derive(Debug, Clone, Copy, Default)]
pub struct Around<'a> {
    /// The ride whose own card is open.
    pub card: Option<u32>,
    /// The room the rider rides in.
    pub riding: Option<&'a str>,
    /// Lines are wanted (`display.ride_messages`).
    pub on: bool,
    /// A line has a place on the screen: the rider sees it.
    pub drawn: bool,
}

/// The line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Line {
    pub key: u32,
    pub title: String,
    pub says: String,
    /// It has *Join*; without, it says why it goes.
    pub join: bool,
    /// Its tone was not heard yet.
    pub rings: bool,
}

impl Subscription {
    fn new(ride: Ride) -> Self {
        Self {
            ride,
            opens: None,
            away: false,
            open: None,
            over: None,
            missing: 0,
            odd: 0,
            seen: false,
            rang: false,
        }
    }

    pub(super) fn is(&self, key: u32) -> bool {
        self.ride.key == key
    }

    /// Nobody will ride it, and the rider has not seen that yet.
    pub(super) fn is_news(&self, p: &Planned) -> bool {
        !self.seen && self.ride.starts > p.now && p.sub_over(self.ride.key).is_some()
    }

    /// The server has another start for it.
    fn moved(&mut self, starts: UnixMs, now: UnixMs) {
        self.ride.starts = starts;
        (self.opens, self.over, self.open, self.odd) = (None, None, None, 0);
        self.opens_anew(now);
    }

    /// An opening still to come has a line of its own, whatever became of the
    /// last one. (Moved by a few minutes the room just stays open.)
    fn opens_anew(&mut self, now: UnixMs) {
        if self.opens_at() > now {
            (self.away, self.rang) = (false, false);
        }
    }

    fn opens_at(&self) -> UnixMs {
        let starts = self.ride.starts;
        (self.opens)
            .filter(|t| (starts - LONGEST_MS..=starts).contains(t))
            .unwrap_or(starts - USUAL_MS)
    }

    /// What its line says at its end.
    fn ending(&self, says: String) -> Ending {
        Ending {
            key: self.ride.key,
            title: cut(&self.ride.title, NAME_CHARS),
            says,
            since_s: None,
            until: self.ride.starts + TOO_LATE_MS,
        }
    }

    /// Whether joining its open room still makes sense.
    fn in_time(&self, now: UnixMs) -> bool {
        now < self.ride.starts + TOO_LATE_MS
    }

    /// Whether the line asks to join it.
    fn calls(&self, now: UnixMs) -> bool {
        self.open.is_some() && !self.away && self.over.is_none() && self.in_time(now)
    }
}

impl Planned {
    /// The subscriptions as kept on this device ([`Self::subscriptions`]).
    pub fn set_subscriptions(&mut self, kept: &Value) {
        let of = |v: &Value| {
            let room = v.get("room")?.as_str()?;
            let ride = Ride::of(&json!({
                "id": v.get("id")?.as_str()?.parse::<i64>().ok()?,
                "title": v.get("title"),
                "starts_at": v.get("starts")?.as_i64()?,
                "world": v.get("world"),
                "join": format!("?room={room}"),
            }))?;
            let mut s = Subscription::new(ride);
            s.opens = v.get("opens").and_then(Value::as_i64);
            s.away = v.get("away").and_then(Value::as_bool).unwrap_or(false);
            Some(s)
        };
        let list = kept.as_array().map_or(&[][..], |v| v);
        self.subs = list.iter().filter_map(of).take(MOST).collect();
        self.sort();
    }

    /// What is kept of them.
    pub fn subscriptions(&self) -> Value {
        let of = |s: &Subscription| {
            json!({
                "id": s.ride.id,
                "title": s.ride.title,
                "starts": s.ride.starts / 1000,
                "room": s.ride.room,
                "world": s.ride.world,
                "opens": s.opens,
                "away": s.away,
            })
        };
        self.subs.iter().map(of).collect()
    }

    pub fn has_subscriptions(&self) -> bool {
        !self.subs.is_empty() || self.ending.is_some()
    }

    pub fn is_subscribed(&self, key: u32) -> bool {
        self.sub(key).is_some()
    }

    /// The subscribed rides' keys, soonest first.
    pub fn subscribed(&self) -> Vec<u32> {
        let mut out: Vec<&Subscription> = self.subs.iter().collect();
        out.sort_by_key(|s| s.ride.starts);
        out.into_iter().map(|s| s.ride.key).collect()
    }

    pub(super) fn sub(&self, key: u32) -> Option<&Subscription> {
        self.subs.iter().find(|s| s.ride.key == key)
    }

    fn sub_mut(&mut self, key: u32) -> Option<&mut Subscription> {
        self.subs.iter_mut().find(|s| s.ride.key == key)
    }

    /// The ride of a subscription, for one the list does not have.
    pub(super) fn sub_ride(&self, key: u32) -> Option<&Ride> {
        self.sub(key).map(|s| &s.ride)
    }

    /// [`SUBSCRIBE_COMMAND`].
    pub fn subscribe(&mut self, key: u32, on: bool) -> Result<String, &'static str> {
        if !on {
            let i = self.subs.iter().position(|s| s.ride.key == key);
            let s = self.subs.remove(i.ok_or("not subscribed to such a ride")?);
            self.ending = None;
            self.sort();
            return Ok(format!("not subscribed to {} any more", s.ride.title));
        }
        if self.is_subscribed(key) {
            return Err("subscribed already");
        }
        if self.subs.len() >= MOST {
            return Err("subscribed to too many rides");
        }
        let (ride, there) = self.find(key).ok_or("no such ride")?;
        if !there {
            return Err("this ride is no longer planned");
        }
        let mut s = Subscription::new(ride.clone());
        s.opens = (self.answer(key).filter(|_| !self.disagrees(key))).and_then(|a| a.opens_at);
        let title = s.ride.title.clone();
        self.subs.push(s);
        self.sort();
        Ok(format!("subscribed to {title}"))
    }

    /// The server's list: the subscribed rides' new times, and which are not
    /// in it.
    pub(super) fn subs_listed(&mut self) {
        for s in &mut self.subs {
            match self.rides.iter().find(|r| r.key == s.ride.key) {
                Some(r) => {
                    s.missing = 0;
                    let at = std::mem::replace(&mut s.ride, r.clone()).starts;
                    if at != r.starts {
                        // (Its line stands: the list may know before the room.)
                        let stood = self.shown == Some(r.key) && s.open.is_some();
                        s.moved(r.starts, self.now);
                        if stood {
                            let says = new_time(&self.zone, r.starts, self.now);
                            self.ending = Some(s.ending(says));
                        }
                    }
                }
                None => s.missing = s.missing.saturating_add(1),
            }
        }
    }

    /// What its room said, for the line.
    pub(super) fn sub_said(&mut self, key: u32, reply: &Reply, full: bool) {
        let now = self.now;
        let showing = self.shown == Some(key);
        let zone = self.zone.clone();
        let Some(s) = self.sub_mut(key) else { return };
        let mut ends = None;
        match reply {
            Reply::Open => (s.open, s.over, s.odd) = (Some(full), None, 0),
            Reply::Unreachable(_) => {}
            Reply::Room(a) => match a.state.unwrap_or(RoomState::Unknown) {
                RoomState::Planned => {
                    (s.over, s.odd) = (None, 0);
                    let sec = |ms: UnixMs| ms.div_euclid(1000);
                    let now = a.now.unwrap_or(now);
                    if let Some(at) = a.starts_at.filter(|t| sec(*t) != sec(s.ride.starts)) {
                        s.moved(at, now);
                        ends = Some(new_time(&zone, at, now));
                    } else if s.open.is_some() {
                        ends = Some("Its room is not open yet.".into());
                    }
                    s.open = None;
                    s.opens = a.opens_at.or(s.opens);
                    s.opens_anew(now);
                }
                RoomState::Unknown => {
                    s.odd += 1;
                    if s.open.is_some() && s.odd >= ODD_ANSWERS {
                        (s.open, s.away) = (None, true);
                        ends = Some("Its room is closed.".into());
                    }
                }
                over => {
                    let says = match over {
                        RoomState::Cancelled => "is cancelled",
                        RoomState::Failed => "could not be opened",
                        _ => "is over",
                    };
                    (s.open, s.over) = (None, Some(says));
                    ends = Some(format!("This ride {says}."));
                }
            },
        }
        if let Some(says) = ends.filter(|_| showing) {
            let ending = s.ending(says);
            self.ending = Some(ending);
        }
    }

    /// Whether nothing more is asked about it, whatever the time.
    pub fn sub_is_over(&self, key: u32) -> bool {
        self.sub(key).is_none_or(|s| s.over.is_some())
    }

    /// How long until the server is asked for the room of a subscribed ride
    /// (ms; `jitter` 0 – 1 spreads the riders); `None`: not any more.
    /// `first`: nothing was asked yet, or the ride was moved.
    ///
    /// Rarely: from an hour before the room opens every ten minutes, at the
    /// opening within twenty seconds, then while the line shows once a minute;
    /// after it every few minutes, for the ride may still be moved.
    pub fn subscribed_ask(&self, key: u32, first: bool, now: UnixMs, jitter: f64) -> Option<i64> {
        let s = self.sub(key)?;
        if s.over.is_some() || !s.in_time(now) {
            return None;
        }
        let part = |ms: f64| (ms * jitter.clamp(0.0, 1.0)) as i64;
        let before = s.opens_at() - now;
        Some(if before > NEAR_MS {
            before - NEAR_MS + part(20.0 * 60_000.0)
        } else if first {
            part(5_000.0)
        } else if s.open.is_some() && s.away {
            5 * 60_000 + part(3.0 * 60_000.0)
        } else if s.open.is_some() {
            60_000 + part(30_000.0)
        } else if before > 0 {
            (8 * 60_000 + part(4.0 * 60_000.0)).min(before + 2_000 + part(18_000.0))
        } else if -before < LATE_MS {
            20_000 + part(20_000.0)
        } else {
            100_000 + part(40_000.0)
        })
    }

    /// Each frame: the line now, by the server's time and the app's (s).
    pub fn follow_line(&mut self, around: Around, now: UnixMs, app_s: f64) -> Option<Line> {
        let mut full = None;
        for s in &mut self.subs {
            let here =
                around.card == Some(s.ride.key) || around.riding.is_some_and(|r| r == s.ride.room);
            // (Its own card says it, and joins by itself.)
            if s.open.is_some() && here {
                s.away = true;
            }
            if s.open == Some(true) && s.calls(now) && around.on {
                s.away = true;
                full = Some(s.ending(if s.rang {
                    "Its room is full now.".into()
                } else {
                    "Its room is open, but full.".into()
                }));
            }
        }
        if full.is_some() {
            self.ending = full;
        }
        if !around.on {
            (self.shown, self.ending) = (None, None);
            return None;
        }
        if let Some(e) = &mut self.ending {
            // (Its seconds begin when it is seen: there may be no place.)
            if around.drawn {
                e.since_s.get_or_insert(app_s);
            }
            if e.since_s.map_or(now < e.until, |t| app_s - t < END_S) {
                self.shown = Some(e.key);
                return Some(Line {
                    key: e.key,
                    title: e.title.clone(),
                    says: e.says.clone(),
                    ..Line::default()
                });
            }
            self.ending = None;
        }
        // The one that shows stays, else the ride that starts first.
        let calls = |k: &u32| self.sub(*k).is_some_and(|s| s.calls(now));
        let key = (self.shown.filter(calls)).or_else(|| self.subscribed().into_iter().find(calls));
        self.shown = key;
        let s = self.sub(key?)?;
        let at = s.ride.starts;
        let away = self.zone.distance(at, now - now.rem_euclid(60_000));
        Some(Line {
            key: s.ride.key,
            title: cut(&s.ride.title, NAME_CHARS),
            says: if at <= now {
                format!("The ride has started {away}.")
            } else {
                format!("The room is open, it starts {away}.")
            },
            join: true,
            rings: !s.rang,
        })
    }

    /// The tone of its line was played.
    pub fn rang(&mut self, key: u32) {
        if let Some(s) = self.sub_mut(key) {
            s.rang = true;
        }
    }

    /// The rider put the line away, or is in the room: not again for this
    /// opening.
    pub fn put_away(&mut self, key: u32) {
        if self.ending.as_ref().is_some_and(|e| e.key == key) {
            self.ending = None;
        }
        if let Some(s) = self.sub_mut(key).filter(|s| s.open.is_some()) {
            s.away = true;
        }
    }

    /// The rider rides in `room`.
    pub fn joined_room(&mut self, room: &str) {
        let key = self.subs.iter().find(|s| s.ride.room == room);
        if let Some(key) = key.map(|s| s.ride.key) {
            self.put_away(key);
        }
    }

    /// What became of a subscribed ride nobody will ride: "cancelled".
    pub(super) fn sub_over(&self, key: u32) -> Option<&'static str> {
        let s = self.sub(key)?;
        let said = self.answer(key).and_then(|a| a.state);
        match (s.over, said) {
            (Some("is cancelled"), _) | (_, Some(RoomState::Cancelled)) => Some("cancelled"),
            (Some("could not be opened"), _) | (_, Some(RoomState::Failed)) => {
                Some("its room did not open")
            }
            (Some(_), _) | (_, Some(RoomState::Ended)) => Some("over"),
            _ if self.known == Known::Here && s.missing > 0 && !self.open_now(key) => {
                Some(if s.ride.starts < self.now {
                    "over"
                } else {
                    "no longer planned"
                })
            }
            _ => None,
        }
    }

    /// Whether the rider sees the planned rides now (`page`): what is over is
    /// said there once, and goes with the page. What has been ridden goes
    /// without a word.
    pub fn tidy_subscriptions(&mut self, page: bool, now: UnixMs) {
        let gone: Vec<(u32, bool, bool)> = (self.subs.iter())
            .map(|s| {
                let over = self.sub_over(s.ride.key);
                // (One list without it may be a server that just started.)
                let sure = s.over.is_some() || s.missing != 1;
                let past = now >= s.ride.starts + TOO_LATE_MS;
                let old = past && (over.is_some() || now >= s.ride.starts + OVER_MS);
                (
                    s.ride.key,
                    over.is_some(),
                    old || sure && over.is_some() && s.seen && !page,
                )
            })
            .collect();
        let mut dropped = false;
        for (key, over, drop) in gone {
            if drop && self.shown != Some(key) {
                self.subs.retain(|s| s.ride.key != key);
                dropped = true;
            } else if let Some(s) = self.sub_mut(key) {
                s.seen = over && (s.seen || page);
            }
        }
        if dropped {
            self.sort();
        }
    }

    /// The subscribed rides the server's list does not have: before it.
    pub(super) fn unlisted(&self) -> impl Iterator<Item = &Ride> {
        (self.subs.iter())
            .map(|s| &s.ride)
            .filter(|r| !self.rides.iter().any(|l| l.key == r.key))
    }

    /// The row *Subscribe* of its card, or *Unsubscribe*.
    pub(super) fn sub_row(&self, key: u32) -> Option<Row> {
        let (r, there) = self.find(key)?;
        let line = |to: &str| format!("{SUBSCRIBE_COMMAND} {key} {to}");
        if self.is_subscribed(key) {
            return Some(Row::action(UNSUBSCRIBE, line("off")));
        }
        let ahead = there && r.starts > self.now && !self.open_now(key);
        (ahead && self.can_subscribe && self.ended(key).is_none())
            .then(|| Row::action(SUBSCRIBE, line("on")))
    }

    /// The small line of that row.
    pub(super) fn sub_row_says(&self, line: &str) -> &'static str {
        match (subscribe_line(line), self.tells) {
            (Some((_, true)), _) => "tells you when it opens",
            (Some((key, false)), _) if self.sub_over(key).is_some() => "nothing to wait for",
            (_, true) => "you are told when it opens",
            (_, false) => "messages are off in Settings",
        }
    }

    /// What the line's question says of the ride: "Evening loop" and when it
    /// starts.
    pub fn join_text(&self, key: u32) -> Option<String> {
        let (r, _) = self.find(key)?;
        let away = self.away(r.starts);
        let when = if r.starts <= self.now {
            "started"
        } else {
            "starts"
        };
        Some(format!(
            "Ride with \"{}\"? It {when} {away}.",
            cut(&r.title, NAME_CHARS)
        ))
    }

    /// The room of a ride.
    pub fn room_of(&self, key: u32) -> Option<String> {
        self.find(key).map(|(r, _)| r.room.clone())
    }
}

/// What the line says of a ride that was moved.
fn new_time(zone: &LocalZone, at: UnixMs, now: UnixMs) -> String {
    format!("It has a new time: {}.", zone.when(at, now))
}

/// `planned.subscribe KEY on|off` as the menu's row runs it.
pub fn subscribe_line(line: &str) -> Option<(u32, bool)> {
    let mut words = line.strip_prefix(SUBSCRIBE_COMMAND)?.split_whitespace();
    let key = words.next()?.parse().ok()?;
    match words.next()? {
        "on" => Some((key, true)),
        "off" => Some((key, false)),
        _ => None,
    }
}
