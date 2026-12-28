//! The ride begins when the rider sees it (spec 3.2.8 stage 10): while the
//! app still shows its loading picture the rider stands at the start, the
//! ride's clock is at zero and nothing is recorded.
//!
//! The app says so before the hello ([`ClientCore::wait_at_start`]); the
//! server holds the rider (`Hello.holds_start`) until
//! [`ClientCore::ready_message`] tells it that the picture is gone
//! ([`ClientCore::begin_ride`]). An older server does not hold: there the
//! rider rolls as before, but clock and recording begin with the picture.

use super::*;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
enum When {
    /// No loading picture: the ride began with its session.
    #[default]
    AtOnce,
    /// The loading picture is there.
    Waits,
    /// It went at this game time (s).
    Began(f64),
}

/// The wait at the start.
#[derive(Debug, Clone, Default)]
pub(crate) struct StartWait {
    when: When,
    /// The server holds the rider and was not told yet.
    held: bool,
    /// When it last heard that the ride still loads (game time, s).
    said_s: Option<f64>,
}

/// How often the server hears that the ride still loads (s): well within
/// the time after which it lets a silent app's rider go.
pub const STILL_LOADING_EVERY_S: f64 = 20.0;

/// The ride is not to be seen yet: the server goes on holding the rider.
/// Only to one whose Welcome holds ([`v1::Welcome`] `holds_start`).
pub fn still_loading() -> Vec<u8> {
    encode(&ocw_protocol::client_message(C::Ready(v1::RideReady {
        still_loading: true,
    })))
}

impl StartWait {
    pub fn waits(&self) -> bool {
        self.when == When::Waits
    }

    pub fn on_welcome(&mut self, held: bool) {
        self.held = held;
    }
}

impl ClientCore {
    /// The app shows a loading picture first: the ride waits for
    /// [`Self::begin_ride`]. Before the hello.
    pub fn wait_at_start(&mut self) {
        self.start.when = When::Waits;
    }

    /// Whether the ride still waits for its picture.
    pub fn waits_at_start(&self) -> bool {
        self.start.waits()
    }

    /// The rider sees the ride, at game time `now_s`. `false`: it did not
    /// wait.
    pub fn begin_ride(&mut self, now_s: f64) -> bool {
        let waited = self.start.waits();
        if waited {
            self.start.when = When::Began(now_s);
        }
        waited
    }

    /// The message that renews the server's hold while the picture is not
    /// there, every [`STILL_LOADING_EVERY_S`] (ask every frame).
    pub fn still_loading_message(&mut self, now_s: f64) -> Option<Vec<u8>> {
        let s = &mut self.start;
        let due = (s.said_s).is_none_or(|t| now_s - t >= STILL_LOADING_EVERY_S);
        (s.waits() && s.held && due).then(|| {
            s.said_s = Some(now_s);
            still_loading()
        })
    }

    /// The message that ends the server's hold, once (ask every frame; it
    /// is due only after the Welcome).
    pub fn ready_message(&mut self) -> Option<Vec<u8>> {
        (!self.start.waits() && std::mem::take(&mut self.start.held)).then(|| {
            encode(&ocw_protocol::client_message(C::Ready(
                v1::RideReady::default(),
            )))
        })
    }

    /// The ride time at `now_s` for a session that is `session_s` old: from
    /// the moment the rider saw the ride, or from the session's new begin
    /// after that (a restart on a server).
    pub fn ride_time_s(&self, now_s: f64, session_s: f64) -> f64 {
        match self.start.when {
            When::AtOnce => session_s,
            When::Waits => 0.0,
            When::Began(at) => (now_s - at).min(session_s).max(0.0),
        }
    }

    /// Standing at the start by the server's word: before an event's
    /// start signal, or until the rider sees the ride.
    pub(super) fn held_at_start(&self) -> bool {
        self.event.holds(self.rider_id) || (self.start.waits() && self.start.held)
    }
}
