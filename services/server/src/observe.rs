//! What the game loop counts in one tick for a server's observers (the
//! hosted server's status page and statistics, spec 11.5 *Status page*,
//! live in the private hosting repository): riders on the road, people and
//! bots apart, their speeds, rides started, riders in voice, and each
//! rider by the name it rides under – no account, address, device or
//! position ([`crate::GameServer::public_observation`]).
//!
//! Pure; also in the wasm build.

/// Speeds above this (m/s, 108 km/h) are counted as this much: a glitch
/// or a teleport must not add hundreds of kilometres.
pub const MAX_COUNTED_MPS: f64 = 30.0;

/// One rider on the road in this tick: what the other riders see of it
/// (its name tag), no account, address or position.
#[derive(Debug, Clone, PartialEq)]
pub struct RiderTick {
    /// Stable for one ride (a client's connection, a server rider's id);
    /// only used to follow the ride, never published.
    pub key: u64,
    /// The name it rides under, as the game shows it to the others.
    pub name: String,
    pub bot: bool,
    /// The Echo rider (spec 7 *Echo bot*).
    pub echo: bool,
    /// m/s, counted like [`Observation::add`] (capped).
    pub speed_mps: f64,
}

/// What the game loop counts in one tick (no positions).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Observation {
    /// Riders on the road now: people, and bots (server bots, the Echo
    /// rider, `ocw-bot` clients).
    pub humans: u32,
    pub bots: u32,
    /// The sum of their speeds (m/s), each capped at [`MAX_COUNTED_MPS`].
    pub humans_mps: f64,
    pub bots_mps: f64,
    /// Rides started since the game server started (a monotonic counter:
    /// a new connection's first hello; a world switch is no new ride).
    pub rides_humans: u64,
    pub rides_bots: u64,
    /// Riders who say they are in the voice room now.
    pub voice: u32,
    /// The riders on the road, named (see [`Self::add_named`]).
    pub riders: Vec<RiderTick>,
}

/// A speed as it is counted: finite, at most [`MAX_COUNTED_MPS`].
pub fn counted(speed_mps: f64) -> f64 {
    if speed_mps.is_finite() {
        speed_mps.abs().min(MAX_COUNTED_MPS)
    } else {
        0.0
    }
}

impl Observation {
    /// Adds one rider with its speed (m/s) to the counts.
    pub fn add(&mut self, bot: bool, speed_mps: f64) {
        let v = counted(speed_mps);
        if bot {
            self.bots += 1;
            self.bots_mps += v;
        } else {
            self.humans += 1;
            self.humans_mps += v;
        }
    }

    /// Adds one rider to the counts and to the named list.
    pub fn add_named(&mut self, key: u64, name: &str, bot: bool, echo: bool, speed_mps: f64) {
        self.add(bot, speed_mps);
        self.riders.push(RiderTick {
            key,
            name: name.to_owned(),
            bot,
            echo,
            speed_mps: counted(speed_mps),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glitches_count_at_most_the_cap() {
        let mut o = Observation::default();
        o.add(false, 500.0);
        o.add(false, f64::NAN);
        o.add(true, -3.0);
        assert_eq!(o.humans_mps, MAX_COUNTED_MPS);
        assert_eq!(o.bots_mps, 3.0);
        assert_eq!((o.humans, o.bots), (2, 1));
    }

    #[test]
    fn named_riders_are_counted_and_listed() {
        let mut o = Observation::default();
        o.add_named(1, "Ada Rider", false, false, 8.0);
        o.add_named(2, "Echo", true, true, 99.0);
        assert_eq!((o.humans, o.bots), (1, 1));
        assert_eq!(o.riders.len(), 2);
        assert_eq!(o.riders[1].speed_mps, MAX_COUNTED_MPS);
        assert!(o.riders[1].echo && o.riders[1].bot);
    }
}
