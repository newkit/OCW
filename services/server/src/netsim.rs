//! A simulated network for tests (spec 6.2.1 *Measuring and testing*,
//! 11.4.2 S2): latency with jitter, random loss and Gilbert–Elliott loss
//! bursts, reordering, duplicates, outages – seeded and deterministic, no
//! sockets, no threads, no clock of its own (wasm-safe).
//!
//! A [`Link`] carries messages one way. It knows the game connection's
//! two channels (spec 6.2): **datagrams** are lost, reordered and
//! duplicated as the profile says; the **stream** never loses anything
//! but delays a lost packet by a round trip (a retransmission) and with
//! it everything sent after it (head-of-line blocking, as QUIC's single
//! reliable stream does). During an outage datagrams are lost and the
//! stream waits until the outage is over.
//!
//! Use one link for each direction: [`Link::send`] at the sender's time,
//! [`Link::receive`] at the receiver's time returns what has arrived
//! until then, with its arrival time, in arrival order.

/// Which channel a message goes on (spec 6.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    /// Unreliable, unordered (snapshots, sensor samples).
    Datagram,
    /// Reliable and in order (everything else).
    Stream,
}

/// What a network does to the messages (all times in seconds).
#[derive(Debug, Clone, PartialEq)]
pub struct Profile {
    pub name: &'static str,
    /// One-way delay.
    pub latency_s: f64,
    /// Each message is delayed by a further uniform −jitter … +jitter
    /// (never below 0 in total).
    pub jitter_s: f64,
    /// Random loss of a datagram (0 – 1), outside bursts.
    pub loss: f64,
    /// Gilbert–Elliott bursts: the chance per message to enter the bad
    /// state and the mean burst length in messages; every datagram in the
    /// bad state is lost. 0 = no bursts.
    pub burst_enter: f64,
    pub burst_len: f64,
    /// A datagram is held back by `reorder_s` with this chance (it then
    /// comes after the next one: a swap of neighbours).
    pub reorder: f64,
    pub reorder_s: f64,
    /// A datagram comes twice with this chance.
    pub duplicate: f64,
    /// Outages: (start, length) on the sender's clock.
    pub outages: Vec<(f64, f64)>,
}

impl Default for Profile {
    fn default() -> Self {
        Self::lan()
    }
}

impl Profile {
    /// A perfect link with a 1 ms delay.
    pub fn lan() -> Self {
        Self {
            name: "lan",
            latency_s: 0.001,
            jitter_s: 0.0,
            loss: 0.0,
            burst_enter: 0.0,
            burst_len: 0.0,
            reorder: 0.0,
            reorder_s: 0.11,
            duplicate: 0.0,
            outages: Vec::new(),
        }
    }

    /// Home Wi-Fi (11.4.2 Q5 (a)): 20 ± 15 ms, 0.5 % loss in bursts of up
    /// to 3.
    pub fn home_wifi() -> Self {
        Self {
            name: "home-wifi",
            latency_s: 0.020,
            jitter_s: 0.015,
            burst_enter: 0.0025,
            burst_len: 2.0,
            ..Self::lan()
        }
    }

    /// Mobile 4G (11.4.2 Q5 (a)): 60 ± 40 ms, 2 % loss, a 1 s outage
    /// every 2 minutes.
    pub fn mobile_4g() -> Self {
        Self {
            name: "mobile-4g",
            latency_s: 0.060,
            jitter_s: 0.040,
            loss: 0.02,
            outages: (1..30).map(|i| (f64::from(i) * 120.0, 1.0)).collect(),
            ..Self::lan()
        }
    }

    /// Transatlantic (11.4.2 Q5 (a)): 60 ± 5 ms one way, 0.5 % loss.
    pub fn transatlantic() -> Self {
        Self {
            name: "transatlantic",
            latency_s: 0.060,
            jitter_s: 0.005,
            loss: 0.005,
            ..Self::lan()
        }
    }

    /// The limit of spec 6.3 (11.4.2 Q5 (b)): 125 ± 40 ms one way, 5 % loss.
    pub fn bad() -> Self {
        Self {
            name: "bad",
            latency_s: 0.125,
            jitter_s: 0.040,
            loss: 0.05,
            ..Self::lan()
        }
    }

    /// The reference profile of spec 6.2.1: 5 % random loss, 80 ± 40 ms.
    pub fn reference() -> Self {
        Self {
            name: "reference",
            latency_s: 0.080,
            jitter_s: 0.040,
            loss: 0.05,
            ..Self::lan()
        }
    }

    /// A LAN with neighbours swapped (10 %) and 5 % duplicates (6.2.1).
    pub fn reordering() -> Self {
        Self {
            name: "reordering",
            latency_s: 0.020,
            reorder: 0.10,
            duplicate: 0.05,
            ..Self::lan()
        }
    }

    /// A LAN that is gone for 5 s every 2 minutes (6.2 *After a drop*):
    /// a Wi-Fi hand-over, a router's hiccup.
    pub fn drop_5s() -> Self {
        Self {
            name: "drop-5s",
            latency_s: 0.020,
            outages: (1..30).map(|i| (f64::from(i) * 120.0, 5.0)).collect(),
            ..Self::lan()
        }
    }

    /// A LAN with one outage of `len_s` starting at `at_s`.
    pub fn outage(at_s: f64, len_s: f64) -> Self {
        Self {
            name: "outage",
            latency_s: 0.020,
            outages: vec![(at_s, len_s)],
            ..Self::lan()
        }
    }

    /// The named profiles (`lan`, `home-wifi`, `mobile-4g`,
    /// `transatlantic`, `bad`, `reference`, `reordering`, `drop-5s`).
    pub fn named(name: &str) -> Option<Self> {
        Some(match name {
            "lan" => Self::lan(),
            "home-wifi" => Self::home_wifi(),
            "mobile-4g" => Self::mobile_4g(),
            "transatlantic" => Self::transatlantic(),
            "bad" => Self::bad(),
            "reference" => Self::reference(),
            "reordering" => Self::reordering(),
            "drop-5s" => Self::drop_5s(),
            _ => return None,
        })
    }

    fn outage_end(&self, at_s: f64) -> Option<f64> {
        self.outages
            .iter()
            .find(|(start, len)| at_s >= *start && at_s < start + len)
            .map(|(start, len)| start + len)
    }
}

/// A small seeded generator (SplitMix64): the same seed, the same network.
#[derive(Debug, Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in [0, 1).
    pub fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }

    pub fn chance(&mut self, p: f64) -> bool {
        p > 0.0 && self.unit() < p
    }
}

/// What a link did (for the tests' reports).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LinkStats {
    pub sent: u64,
    pub lost: u64,
    pub reordered: u64,
    pub duplicated: u64,
    pub retransmitted: u64,
    pub delivered: u64,
}

#[derive(Debug, Clone)]
struct InFlight {
    at_s: f64,
    order: u64,
    bytes: Vec<u8>,
}

/// One direction of a simulated connection (see the module docs).
#[derive(Debug, Clone)]
pub struct Link {
    profile: Profile,
    rng: Rng,
    bad: bool,
    flight: Vec<InFlight>,
    order: u64,
    /// The stream delivers in order: nothing before this time.
    stream_free_s: f64,
    stats: LinkStats,
}

impl Link {
    pub fn new(profile: Profile, seed: u64) -> Self {
        Self {
            profile,
            rng: Rng::new(seed),
            bad: false,
            flight: Vec::new(),
            order: 0,
            stream_free_s: f64::NEG_INFINITY,
            stats: LinkStats::default(),
        }
    }

    pub fn profile(&self) -> &Profile {
        &self.profile
    }

    pub fn stats(&self) -> LinkStats {
        self.stats
    }

    fn delay(&mut self) -> f64 {
        let j = (self.rng.unit() * 2.0 - 1.0) * self.profile.jitter_s;
        (self.profile.latency_s + j).max(0.0)
    }

    /// Whether the next packet is lost (random or in a burst).
    fn lose(&mut self) -> bool {
        let p = &self.profile;
        if self.bad {
            // The entry was the first loss: on average `burst_len` in all.
            if p.burst_len <= 2.0 || self.rng.chance(1.0 / (p.burst_len - 1.0)) {
                self.bad = false;
            }
            return true;
        }
        if self.rng.chance(p.burst_enter) {
            self.bad = p.burst_len > 1.0;
            return true;
        }
        self.rng.chance(p.loss)
    }

    fn push(&mut self, at_s: f64, bytes: Vec<u8>) {
        self.order += 1;
        self.flight.push(InFlight {
            at_s,
            order: self.order,
            bytes,
        });
    }

    /// Sends `bytes` at `now_s` on `channel`.
    pub fn send(&mut self, now_s: f64, channel: Channel, bytes: Vec<u8>) {
        self.stats.sent += 1;
        let outage = self.profile.outage_end(now_s);
        match channel {
            Channel::Datagram => {
                if outage.is_some() || self.lose() {
                    self.stats.lost += 1;
                    return;
                }
                let mut at = now_s + self.delay();
                if self.rng.chance(self.profile.reorder) {
                    at += self.profile.reorder_s;
                    self.stats.reordered += 1;
                }
                if self.rng.chance(self.profile.duplicate) {
                    self.stats.duplicated += 1;
                    let again = at + self.delay() * 0.25;
                    self.push(again, bytes.clone());
                }
                self.push(at, bytes);
            }
            Channel::Stream => {
                // Sent when the path is back; a lost packet comes a round
                // trip later; nothing overtakes what was sent before.
                let start = outage.unwrap_or(now_s);
                let mut at = start + self.delay();
                if self.lose() {
                    self.stats.retransmitted += 1;
                    at += 2.0 * self.profile.latency_s.max(0.001) + self.delay();
                }
                at = at.max(self.stream_free_s);
                self.stream_free_s = at;
                self.push(at, bytes);
            }
        }
    }

    /// Everything that has arrived by `now_s`, in arrival order, with its
    /// arrival time.
    pub fn receive(&mut self, now_s: f64) -> Vec<(f64, Vec<u8>)> {
        let (mut due, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.flight)
            .into_iter()
            .partition(|m| m.at_s <= now_s);
        self.flight = rest;
        due.sort_by(|a, b| a.at_s.total_cmp(&b.at_s).then(a.order.cmp(&b.order)));
        self.stats.delivered += due.len() as u64;
        due.into_iter().map(|m| (m.at_s, m.bytes)).collect()
    }

    /// Messages still on the way.
    pub fn in_flight(&self) -> usize {
        self.flight.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(profile: Profile, seed: u64, n: u32, channel: Channel) -> (Link, Vec<(f64, u32)>) {
        let mut link = Link::new(profile, seed);
        let mut got = Vec::new();
        for i in 0..n {
            let t = f64::from(i) * 0.1;
            link.send(t, channel, i.to_le_bytes().to_vec());
            for (at, b) in link.receive(t) {
                got.push((at, u32::from_le_bytes(b.try_into().unwrap())));
            }
        }
        for (at, b) in link.receive(f64::INFINITY) {
            got.push((at, u32::from_le_bytes(b.try_into().unwrap())));
        }
        (link, got)
    }

    #[test]
    fn a_lan_delivers_everything_in_order() {
        let (link, got) = run(Profile::lan(), 1, 1000, Channel::Datagram);
        assert_eq!(got.len(), 1000);
        assert!(got.windows(2).all(|w| w[0].1 < w[1].1));
        assert_eq!(link.stats().lost, 0);
    }

    /// Seed 7, 100,000 datagrams of the reference profile: ~5 % lost, the
    /// delay within 40 – 120 ms with a mean of 80 ms.
    #[test]
    fn the_reference_profile_has_its_statistics() {
        let (link, got) = run(Profile::reference(), 7, 100_000, Channel::Datagram);
        let lost = 1.0 - got.len() as f64 / 100_000.0;
        assert!((lost - 0.05).abs() < 0.005, "loss {lost}");
        let delays: Vec<f64> = got.iter().map(|(at, i)| at - f64::from(*i) * 0.1).collect();
        let mean = delays.iter().sum::<f64>() / delays.len() as f64;
        assert!((mean - 0.080).abs() < 0.002, "mean {mean}");
        assert!(
            delays
                .iter()
                .all(|d| (0.04 - 1e-9..=0.12 + 1e-9).contains(d))
        );
        assert_eq!(link.stats().lost as usize, 100_000 - got.len());
    }

    #[test]
    fn the_same_seed_gives_the_same_network() {
        let a = run(Profile::reference(), 3, 2000, Channel::Datagram).1;
        let b = run(Profile::reference(), 3, 2000, Channel::Datagram).1;
        let c = run(Profile::reference(), 4, 2000, Channel::Datagram).1;
        assert_eq!(a, b);
        assert_ne!(a, c);
    }

    /// Bursts: the losses come in runs of about the mean length.
    #[test]
    fn bursts_lose_runs_of_messages() {
        let p = Profile {
            burst_enter: 0.01,
            burst_len: 3.0,
            ..Profile::lan()
        };
        let (_, got) = run(p, 11, 100_000, Channel::Datagram);
        let ids: Vec<u32> = got.iter().map(|g| g.1).collect();
        let gaps: Vec<u32> = ids
            .windows(2)
            .map(|w| w[1] - w[0] - 1)
            .filter(|g| *g > 0)
            .collect();
        let mean = f64::from(gaps.iter().sum::<u32>()) / gaps.len() as f64;
        assert!((2.5..3.5).contains(&mean), "mean burst {mean}");
    }

    #[test]
    fn reordering_swaps_neighbours_and_duplicates_come_twice() {
        let (link, got) = run(Profile::reordering(), 5, 10_000, Channel::Datagram);
        let swapped = got.windows(2).filter(|w| w[1].1 < w[0].1).count();
        assert!((800..1200).contains(&swapped), "{swapped}");
        let s = link.stats();
        assert!((400..600).contains(&s.duplicated), "{s:?}");
        assert_eq!(got.len() as u64, 10_000 + s.duplicated);
    }

    /// An outage loses the datagrams; the stream waits and delivers all,
    /// in order, after it.
    #[test]
    fn an_outage_loses_datagrams_and_holds_the_stream() {
        let (_, got) = run(Profile::outage(10.0, 1.0), 1, 300, Channel::Datagram);
        assert_eq!(got.len(), 290);
        assert!(got.iter().all(|(_, i)| !(100..110).contains(i)));
        let (_, got) = run(Profile::outage(10.0, 1.0), 1, 300, Channel::Stream);
        assert_eq!(got.len(), 300);
        assert!(got.windows(2).all(|w| w[0].1 < w[1].1 && w[0].0 <= w[1].0));
        let held: Vec<_> = got.iter().filter(|(_, i)| (100..110).contains(i)).collect();
        assert!(held.iter().all(|(at, _)| *at >= 11.0), "{held:?}");
    }

    /// The stream loses nothing but a lost packet holds back the next
    /// ones (head-of-line blocking).
    #[test]
    fn the_stream_is_reliable_with_head_of_line_blocking() {
        let p = Profile {
            loss: 0.2,
            ..Profile::reference()
        };
        let (link, got) = run(p, 9, 2000, Channel::Stream);
        assert_eq!(got.len(), 2000);
        assert!(got.windows(2).all(|w| w[0].1 < w[1].1));
        assert!(link.stats().retransmitted > 300);
        let late = got
            .iter()
            .filter(|(at, i)| at - f64::from(*i) * 0.1 > 0.2)
            .count();
        assert!(late > 300, "{late}");
    }

    #[test]
    fn every_named_profile_is_found() {
        for n in [
            "lan",
            "home-wifi",
            "mobile-4g",
            "transatlantic",
            "bad",
            "reference",
            "reordering",
            "drop-5s",
        ] {
            assert_eq!(Profile::named(n).unwrap().name, n);
        }
        assert!(Profile::named("moon").is_none());
    }
}
