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
    /// the moment the rider saw the ride.
    pub fn ride_time_s(&self, now_s: f64, session_s: f64) -> f64 {
        match self.start.when {
            When::AtOnce => session_s,
            When::Waits => 0.0,
            When::Began(at) => (now_s - at).max(0.0),
        }
    }

    /// Standing at the start by the server's word: before an event's
    /// start signal, or until the rider sees the ride.
    pub(super) fn held_at_start(&self) -> bool {
        self.event.holds(self.rider_id) || (self.start.waits() && self.start.held)
    }
}
