//! Rejoining a shared ride after a lost connection (spec 6.2 *Rejoin*),
//! Bevy-free and shared by the desktop and the browser app.
//!
//! When the link to a remote game server ends without the rider asking
//! for it – a timeout after a network drop, a lost connection, the server
//! restarting – the ride goes on: the own rider rides on by its prediction
//! (the same physics as the server's, no other riders), the HUD says
//! "Reconnecting …", and the app tries again after 1, 2, 4, 8, 16 and then
//! every 30 s ([`backoff_s`]), for as long as the ride is open or until the
//! rider stops it (Ride → *Stop reconnecting*, `net.reconnect stop`).
//!
//! Each try fetches the server's join info again where the ride came from
//! one (the server may have a new certificate after a restart) and checks
//! that its world is still the one ridden ([`world_changed`]); then it
//! connects and says hello with the last Welcome's rejoin token. A server
//! that still has the rider (the drop was shorter than its idle timeout)
//! hands it over – same rider, place and totals (`Welcome.resumed`);
//! otherwise the rider is new on the server, at its start, and the HUD
//! says so ([`rejoined_line`]).
//!
//! [`Reconnector`] is the state machine; the apps own the connections and
//! the join info fetch and tell it what happened. [`verdict`] sorts a
//! refusal: a name still held by the lost connection (the server has not
//! noticed the drop yet) is tried again, another world, course, protocol
//! or a refused sign-in stops the tries and tells the rider.

/// The longest wait between two tries (s).
pub const MAX_BACKOFF_S: f64 = 30.0;
/// How long one try waits for the server's `Welcome` (s): the join's.
pub const TRY_TIMEOUT_S: f64 = crate::join::CONNECT_TIMEOUT_S;
/// How long the "Game server: rejoined …" line stays on the HUD (s).
pub const REJOINED_SHOWN_S: f64 = 6.0;

/// Seconds before try `attempt` (1, 2, …): 1, 2, 4, 8, 16, then 30.
pub fn backoff_s(attempt: u32) -> f64 {
    let n = attempt.saturating_sub(1).min(16);
    f64::from(1u32 << n).min(MAX_BACKOFF_S)
}

/// Where the rejoin is.
#[derive(Debug, Clone, PartialEq)]
pub enum Phase {
    /// Connected (or never lost).
    Online,
    /// Waiting for try `attempt` at `at_s`.
    Waiting { attempt: u32, at_s: f64 },
    /// Try `attempt` is under way since `since_s`.
    Trying { attempt: u32, since_s: f64 },
    /// No more tries: the rider rides on alone (offline), and why.
    Stopped { why: String },
}

/// What a refusal during a try means.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Try again later.
    Retry,
    /// Stop trying and tell the rider this.
    Stop(String),
}

/// The rejoin state machine (see the module docs).
#[derive(Debug, Clone, PartialEq)]
pub struct Reconnector {
    phase: Phase,
    /// Why the link was lost, and when (client time, s).
    lost: Option<(String, f64)>,
    /// Why the last try failed.
    last_error: Option<String>,
    /// The last rejoin: when, whether the server kept the rider, and the
    /// gap (s) without a server.
    rejoined: Option<(f64, bool, f64)>,
    /// Rejoins so far in this ride.
    pub rejoins: u32,
}

impl Default for Reconnector {
    fn default() -> Self {
        Self {
            phase: Phase::Online,
            lost: None,
            last_error: None,
            rejoined: None,
            rejoins: 0,
        }
    }
}

impl Reconnector {
    pub fn phase(&self) -> &Phase {
        &self.phase
    }

    /// Waiting for a try or trying.
    pub fn active(&self) -> bool {
        matches!(self.phase, Phase::Waiting { .. } | Phase::Trying { .. })
    }

    /// Not connected: waiting, trying or stopped.
    pub fn offline(&self) -> bool {
        self.phase != Phase::Online
    }

    /// Why the link was lost (while offline).
    pub fn lost_reason(&self) -> Option<&str> {
        self.lost.as_ref().map(|(r, _)| r.as_str())
    }

    /// When the link was lost (client time, s).
    pub fn lost_at_s(&self) -> Option<f64> {
        self.lost.as_ref().map(|(_, t)| *t)
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    /// The link ended unexpectedly at `now_s`: the first try is due in
    /// [`backoff_s`]`(1)`. Returns `false` (nothing changes) while already
    /// offline.
    pub fn on_lost(&mut self, reason: &str, now_s: f64) -> bool {
        if self.offline() {
            return false;
        }
        self.lost = Some((reason.to_owned(), now_s));
        self.last_error = None;
        self.rejoined = None;
        self.phase = Phase::Waiting {
            attempt: 1,
            at_s: now_s + backoff_s(1),
        };
        true
    }

    /// The try due at `now_s`, if one is: the phase becomes *trying* and
    /// its number is returned.
    pub fn due(&mut self, now_s: f64) -> Option<u32> {
        match self.phase {
            Phase::Waiting { attempt, at_s } if now_s >= at_s => {
                self.phase = Phase::Trying {
                    attempt,
                    since_s: now_s,
                };
                Some(attempt)
            }
            _ => None,
        }
    }

    /// Try at once (`net.reconnect now`): the wait ends; after a stop the
    /// tries start again.
    pub fn try_now(&mut self, now_s: f64) {
        match self.phase {
            Phase::Waiting { attempt, .. } => {
                self.phase = Phase::Waiting {
                    attempt,
                    at_s: now_s,
                }
            }
            Phase::Stopped { .. } => {
                self.phase = Phase::Waiting {
                    attempt: 1,
                    at_s: now_s,
                }
            }
            Phase::Online | Phase::Trying { .. } => {}
        }
    }

    /// The try under way has waited longer than [`TRY_TIMEOUT_S`].
    pub fn timed_out(&self, now_s: f64) -> bool {
        matches!(self.phase, Phase::Trying { since_s, .. } if now_s - since_s > TRY_TIMEOUT_S)
    }

    /// The try under way failed (`why`): the next one is scheduled.
    pub fn on_try_failed(&mut self, why: &str, now_s: f64) {
        if let Phase::Trying { attempt, .. } = self.phase {
            let next = attempt + 1;
            self.last_error = Some(why.to_owned());
            self.phase = Phase::Waiting {
                attempt: next,
                at_s: now_s + backoff_s(next),
            };
        }
    }

    /// Joined again at `now_s` (`resumed`: the server kept the rider).
    /// Returns the gap without a server (s); `None` when no rejoin was
    /// under way.
    pub fn on_rejoined(&mut self, resumed: bool, now_s: f64) -> Option<f64> {
        if !self.active() {
            return None;
        }
        let gap = self.lost_at_s().map_or(0.0, |t| (now_s - t).max(0.0));
        self.phase = Phase::Online;
        self.lost = None;
        self.last_error = None;
        self.rejoined = Some((now_s, resumed, gap));
        self.rejoins += 1;
        Some(gap)
    }

    /// No more tries (the rider's *Stop reconnecting*, another world on
    /// the server, a refusal): the ride goes on alone.
    pub fn stop(&mut self, why: &str) {
        if self.offline() {
            self.phase = Phase::Stopped {
                why: why.to_owned(),
            };
        }
    }

    /// A new ride (a join, leaving, another session): online, no history.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// The HUD's line at `now_s` (`None`: nothing to say).
    pub fn notice(&self, now_s: f64) -> Option<String> {
        match &self.phase {
            Phase::Online => {
                let (at, resumed, _) = self.rejoined?;
                (now_s - at < REJOINED_SHOWN_S).then(|| rejoined_line(resumed))
            }
            // Short (at most 36 characters): one line on a phone, clear of
            // the Devices panel on a wide screen; the console says more.
            Phase::Waiting { at_s, .. } => Some(format!(
                "Game server: reconnecting in {:.0} s",
                (at_s - now_s).max(0.0).ceil()
            )),
            Phase::Trying { attempt, .. } => {
                Some(format!("Game server: reconnecting … (try {attempt})"))
            }
            Phase::Stopped { .. } => Some("Game server: offline, riding alone".into()),
        }
    }

    /// `net.reconnect` (status): the state in words.
    pub fn status_line(&self, now_s: f64) -> String {
        let lost = self
            .lost
            .as_ref()
            .map(|(r, t)| format!("lost {:.0} s ago ({r})", (now_s - t).max(0.0)))
            .unwrap_or_default();
        let err = self
            .last_error
            .as_deref()
            .map(|e| format!("; last try: {e}"))
            .unwrap_or_default();
        match &self.phase {
            Phase::Online if self.rejoins > 0 => {
                format!("connected (rejoined {} time(s) in this ride)", self.rejoins)
            }
            Phase::Online => "connected".into(),
            Phase::Waiting { attempt, at_s } => format!(
                "reconnecting: {lost}; try {attempt} in {:.0} s{err}",
                (at_s - now_s).max(0.0)
            ),
            Phase::Trying { attempt, since_s } => format!(
                "reconnecting: {lost}; try {attempt} for {:.0} s{err}",
                (now_s - since_s).max(0.0)
            ),
            Phase::Stopped { why } => format!("not reconnecting: {why}"),
        }
    }
}

/// The HUD's line after a rejoin.
pub fn rejoined_line(resumed: bool) -> String {
    if resumed {
        "Game server: rejoined where you were".into()
    } else {
        "Game server: rejoined at its start".into()
    }
}

/// The console's line after a rejoin (`gap_s` without a server).
pub fn rejoined_console(server: &str, resumed: bool, gap_s: f64) -> String {
    format!(
        "game server: rejoined {server}: {} after {gap_s:.0} s offline",
        if resumed {
            "riding on where you were"
        } else {
            "a new rider at the server's start"
        }
    )
}

/// Whether a refusal during a try is worth another try (see the module
/// docs). `reason` is the server's (or the client's own check's) text.
pub fn verdict(reason: &str) -> Verdict {
    let r = reason.to_ascii_lowercase();
    if r.contains("is taken on this server") {
        // The lost connection still holds the name until the server
        // drops it (its idle timeout): try again.
        return Verdict::Retry;
    }
    if r.contains("world package mismatch")
        || r.contains("course mismatch")
        || r.contains("protocol version")
        || r.contains("signed-in")
        || r.contains("sign-in")
    {
        return Verdict::Stop(reason.to_owned());
    }
    Verdict::Retry
}

/// Whether a link's end is a certificate problem (the server has a new
/// certificate: without join info to fetch the new one from, trying again
/// with the old link cannot work).
pub fn is_certificate_error(reason: &str) -> bool {
    matches!(
        crate::join::JoinFailure::from_closed(reason),
        crate::join::JoinFailure::Certificate(_)
    )
}

/// The world in a join info, for the check on every try: id, version and
/// SHA-256 (what the kiosk and the public join match).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InfoWorld {
    pub world: Option<String>,
    pub version: Option<u64>,
    pub sha256: Option<String>,
    pub route: Option<String>,
}

impl InfoWorld {
    pub fn of(info: &crate::public::JoinInfo) -> Self {
        Self {
            world: info.world.clone(),
            version: info.world_version,
            sha256: info.world_sha256.clone(),
            route: info.route.clone(),
        }
    }
}

/// `Some(why)` when the server's join info names another world (or
/// route) than the one the ride joined: the rider is told instead of
/// joining (spec 6.2 *Rejoin*). A value the old info did not have is not
/// a change.
pub fn world_changed(joined: &InfoWorld, now: &crate::public::JoinInfo) -> Option<String> {
    let now = InfoWorld::of(now);
    let differs = |a: &Option<String>, b: &Option<String>| a.is_some() && a != b;
    let changed = differs(&joined.world, &now.world)
        || (joined.version.is_some() && joined.version != now.version)
        || differs(&joined.sha256, &now.sha256)
        || differs(&joined.route, &now.route);
    if !changed {
        return None;
    }
    let spec = |w: &InfoWorld| match (&w.world, w.version) {
        (Some(id), Some(v)) => format!("{id}@{v}"),
        (Some(id), None) => id.clone(),
        (None, _) => w.route.clone().unwrap_or_else(|| "a test route".into()),
    };
    Some(format!(
        "the server now rides {} (you rode {}): join it again from Ride -> Join",
        spec(&now),
        spec(joined)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tries_back_off_to_thirty_seconds_and_go_on() {
        let waits: Vec<f64> = (1..=8).map(backoff_s).collect();
        assert_eq!(waits, [1.0, 2.0, 4.0, 8.0, 16.0, 30.0, 30.0, 30.0]);
        assert_eq!(backoff_s(1000), 30.0);
        let mut r = Reconnector::default();
        assert!(r.on_lost("connection timed out", 100.0));
        assert!(!r.on_lost("again", 100.5), "only once");
        assert_eq!(r.due(100.5), None);
        let mut now = 101.0;
        let mut starts = Vec::new();
        for _ in 0..8 {
            let attempt = r.due(now).expect("due");
            starts.push(now - 100.0);
            assert!(matches!(r.phase(), Phase::Trying { .. }));
            assert!(r.notice(now).unwrap().contains(&format!("try {attempt}")));
            r.on_try_failed("no answer", now);
            now += backoff_s(attempt + 1);
        }
        // 1, 3, 7, 15, 31, 61, 91, 121 s after the drop: forever.
        assert_eq!(starts, [1.0, 3.0, 7.0, 15.0, 31.0, 61.0, 91.0, 121.0]);
        assert!(r.active());
        assert!(r.status_line(now).contains("last try: no answer"));
    }

    #[test]
    fn a_try_times_out_and_a_rejoin_says_how_long_it_was_offline() {
        let mut r = Reconnector::default();
        r.on_lost(
            "the server closed the connection: server shutting down",
            10.0,
        );
        assert_eq!(
            r.notice(10.2).as_deref(),
            Some("Game server: reconnecting in 1 s")
        );
        assert_eq!(r.due(11.0), Some(1));
        assert!(!r.timed_out(11.0 + TRY_TIMEOUT_S - 0.1));
        assert!(r.timed_out(11.0 + TRY_TIMEOUT_S + 0.1));
        r.on_try_failed("no answer", 31.5);
        assert_eq!(r.due(33.5), Some(2));
        assert_eq!(r.on_rejoined(false, 34.0), Some(24.0));
        assert_eq!(r.phase(), &Phase::Online);
        assert_eq!(r.rejoins, 1);
        assert_eq!(
            r.notice(35.0).as_deref(),
            Some("Game server: rejoined at its start")
        );
        assert_eq!(r.notice(34.0 + REJOINED_SHOWN_S + 0.1), None);
        // Not rejoining: nothing to say.
        assert_eq!(r.on_rejoined(true, 50.0), None);
        assert!(rejoined_line(true).contains("where you were"));
        assert_eq!(
            rejoined_console("ride.example.org", true, 41.6),
            "game server: rejoined ride.example.org: riding on where you were after 42 s offline"
        );
    }

    #[test]
    fn stopping_rides_on_alone_and_a_new_ride_resets() {
        let mut r = Reconnector::default();
        r.stop("nothing");
        assert_eq!(r.phase(), &Phase::Online, "online: nothing to stop");
        r.on_lost("connection lost", 0.0);
        r.stop("you stopped reconnecting");
        assert!(!r.active() && r.offline());
        assert_eq!(r.due(1000.0), None, "no more tries");
        assert_eq!(
            r.notice(5.0).as_deref(),
            Some("Game server: offline, riding alone")
        );
        assert!(!r.on_lost("again", 6.0), "stopped stays stopped");
        r.try_now(7.0);
        assert_eq!(r.due(7.0), Some(1), "net.reconnect now starts again");
        r.reset();
        assert_eq!(r, Reconnector::default());
    }

    #[test]
    fn refusals_are_sorted() {
        assert_eq!(
            verdict("the name \"Ada Rider\" is taken on this server: choose another name"),
            Verdict::Retry
        );
        for stop in [
            "world package mismatch: the server rides liechtenstein (…)",
            "course mismatch: the server rides route \"loop\", this client …",
            "protocol version 2 not supported (server speaks 1); please update",
            "this server needs a signed-in account (Settings -> Account)",
            "sign-in refused (expired): sign in again",
        ] {
            assert!(matches!(verdict(stop), Verdict::Stop(_)), "{stop}");
        }
        assert_eq!(verdict("server full"), Verdict::Retry);
        assert!(is_certificate_error(
            "cannot connect: the cryptographic handshake failed: invalid peer certificate: certificate does not match the pinned fingerprint"
        ));
        assert!(!is_certificate_error("connection timed out"));
    }

    #[test]
    fn another_world_on_the_server_is_told() {
        let info = |w: &str, v: u64, sha: &str| crate::public::JoinInfo {
            link: "ocw://203.0.113.7?cert=ab".into(),
            world: Some(w.into()),
            world_version: Some(v),
            world_sha256: Some(sha.into()),
            ..Default::default()
        };
        let joined = InfoWorld::of(&info("liechtenstein", 14, "aa"));
        assert_eq!(
            world_changed(&joined, &info("liechtenstein", 14, "aa")),
            None
        );
        let why = world_changed(&joined, &info("liechtenstein", 15, "bb")).unwrap();
        assert!(
            why.starts_with("the server now rides liechtenstein@15 (you rode liechtenstein@14)"),
            "{why}"
        );
        assert!(world_changed(&joined, &info("andorra", 3, "cc")).is_some());
        assert!(world_changed(&joined, &info("liechtenstein", 14, "dd")).is_some());
        // An old join info without a SHA-256: only what it said counts.
        let mut older = joined.clone();
        older.sha256 = None;
        assert_eq!(
            world_changed(&older, &info("liechtenstein", 14, "ee")),
            None
        );
    }
}
