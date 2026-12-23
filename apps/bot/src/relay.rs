//! The UDP impairment relay (spec 11.4.2 S8, 6.2.1 N12): between game
//! clients – `ocw-bot`, the desktop app, the browser over WebTransport –
//! and `ocw-server`, in userspace (no root, unlike `tc netem`), with the
//! named network profiles of `ocw_server::netsim` (`lan`, `home-wifi`,
//! `mobile-4g`, `transatlantic`, `bad`, `reference`, `reordering`, `drop-5s`).
//!
//! Every UDP packet goes as a *datagram* of the profile: delayed with
//! jitter, lost at random or in Gilbert–Elliott bursts, swapped with its
//! neighbour, duplicated, dropped during an outage – both ways, each
//! client with its own two links (seeded per client). QUIC's own
//! reliability does the rest: a lost packet of the reliable stream is
//! sent again by the endpoints, as on a real network, so the stream's
//! head-of-line blocking is real here, not modelled.
//!
//! [`RelayCore`] is the pure part (unit-tested, no sockets); `ocw-bot
//! relay` runs it between two UDP sockets per client.

use std::collections::HashMap;
use std::net::SocketAddr;

use ocw_server::netsim::{Channel, Link, LinkStats, Profile};

/// One client's two directions.
#[derive(Debug)]
struct Flow {
    client: SocketAddr,
    up: Link,
    down: Link,
}

/// Where a packet goes now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Delivery {
    /// To the server, from flow `flow`'s own socket.
    ToServer { flow: usize, bytes: Vec<u8> },
    /// To the client at `client`, from the listening socket.
    ToClient { client: SocketAddr, bytes: Vec<u8> },
}

/// What the relay did, per direction.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct RelayStats {
    pub clients: usize,
    pub up: Counts,
    pub down: Counts,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct Counts {
    pub sent: u64,
    pub lost: u64,
    pub reordered: u64,
    pub duplicated: u64,
    pub delivered: u64,
}

impl Counts {
    fn add(&mut self, s: LinkStats) {
        self.sent += s.sent;
        self.lost += s.lost;
        self.reordered += s.reordered;
        self.duplicated += s.duplicated;
        self.delivered += s.delivered;
    }
}

/// The relay's links (see the module docs).
#[derive(Debug)]
pub struct RelayCore {
    profile: Profile,
    seed: u64,
    /// Added to the relay's clock for the profile's outages (s): a
    /// profile's first outage (the 4G one at 120 s) can fall into a short
    /// run.
    clock_offset_s: f64,
    flows: Vec<Flow>,
    by_client: HashMap<SocketAddr, usize>,
}

impl RelayCore {
    pub fn new(profile: Profile, seed: u64, clock_offset_s: f64) -> Self {
        Self {
            profile,
            seed,
            clock_offset_s,
            flows: Vec::new(),
            by_client: HashMap::new(),
        }
    }

    pub fn profile(&self) -> &Profile {
        &self.profile
    }

    /// A packet from `client` at `now_s`; returns its flow and whether
    /// the flow is new (the caller opens its socket to the server).
    pub fn from_client(&mut self, now_s: f64, client: SocketAddr, bytes: Vec<u8>) -> (usize, bool) {
        let (flow, new) = match self.by_client.get(&client) {
            Some(f) => (*f, false),
            None => {
                let i = self.flows.len();
                let seed = self.seed.wrapping_add(2 * i as u64 + 1);
                self.flows.push(Flow {
                    client,
                    up: Link::new(self.profile.clone(), seed),
                    down: Link::new(self.profile.clone(), seed.wrapping_mul(0x9E37_79B9)),
                });
                self.by_client.insert(client, i);
                (i, true)
            }
        };
        let at = now_s + self.clock_offset_s;
        self.flows[flow].up.send(at, Channel::Datagram, bytes);
        (flow, new)
    }

    /// A packet from the server to flow `flow`'s client at `now_s`.
    pub fn from_server(&mut self, now_s: f64, flow: usize, bytes: Vec<u8>) {
        let at = now_s + self.clock_offset_s;
        if let Some(f) = self.flows.get_mut(flow) {
            f.down.send(at, Channel::Datagram, bytes);
        }
    }

    /// Everything due by `now_s`, in order.
    pub fn due(&mut self, now_s: f64) -> Vec<Delivery> {
        let at = now_s + self.clock_offset_s;
        let mut out = Vec::new();
        for (i, f) in self.flows.iter_mut().enumerate() {
            for (_, bytes) in f.up.receive(at) {
                out.push(Delivery::ToServer { flow: i, bytes });
            }
            for (_, bytes) in f.down.receive(at) {
                out.push(Delivery::ToClient {
                    client: f.client,
                    bytes,
                });
            }
        }
        out
    }

    pub fn stats(&self) -> RelayStats {
        let mut s = RelayStats {
            clients: self.flows.len(),
            ..RelayStats::default()
        };
        for f in &self.flows {
            s.up.add(f.up.stats());
            s.down.add(f.down.stats());
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn addr(port: u16) -> SocketAddr {
        SocketAddr::from(([127, 0, 0, 1], port))
    }

    /// The LAN profile passes everything after its millisecond, both ways,
    /// each client on its own flow.
    #[test]
    fn a_lan_relays_both_ways_per_client() {
        let mut r = RelayCore::new(Profile::lan(), 1, 0.0);
        assert_eq!(r.from_client(0.0, addr(5000), vec![1]), (0, true));
        assert_eq!(r.from_client(0.0, addr(5000), vec![2]), (0, false));
        assert_eq!(r.from_client(0.0, addr(5001), vec![3]), (1, true));
        assert!(r.due(0.0).is_empty(), "not before its delay");
        let d = r.due(0.002);
        assert_eq!(
            d,
            vec![
                Delivery::ToServer {
                    flow: 0,
                    bytes: vec![1]
                },
                Delivery::ToServer {
                    flow: 0,
                    bytes: vec![2]
                },
                Delivery::ToServer {
                    flow: 1,
                    bytes: vec![3]
                },
            ]
        );
        r.from_server(0.01, 1, vec![9]);
        assert_eq!(
            r.due(0.02),
            vec![Delivery::ToClient {
                client: addr(5001),
                bytes: vec![9]
            }]
        );
        let s = r.stats();
        assert_eq!((s.clients, s.up.delivered, s.down.delivered), (2, 3, 1));
    }

    /// The *bad* profile loses about its 5 % and delays by 125 ± 40 ms;
    /// the 4G profile's outage moved into the run by the clock offset
    /// drops everything for its second.
    #[test]
    fn profiles_lose_delay_and_black_out() {
        let mut r = RelayCore::new(Profile::named("bad").unwrap(), 7, 0.0);
        for i in 0..10_000 {
            r.from_client(f64::from(i) * 0.001, addr(6000), vec![0; 100]);
        }
        let early = r.due(10.0 + 0.080);
        let all = early.len() + r.due(20.0).len();
        let s = r.stats();
        assert_eq!(s.up.sent, 10_000);
        let loss = s.up.lost as f64 / 10_000.0;
        assert!((loss - 0.05).abs() < 0.01, "{loss}");
        assert_eq!(all as u64, 10_000 - s.up.lost);
        // At most the last 85 ms (the shortest delay) were not due yet.
        assert!(early.len() > all - 130, "{} of {all}", early.len());
        // Mobile 4G: an outage of 1 s at 120 s; with the offset at 10 s.
        let mut r = RelayCore::new(Profile::named("mobile-4g").unwrap(), 3, 110.0);
        for i in 0..300 {
            r.from_client(f64::from(i) * 0.1, addr(6001), vec![1]);
        }
        let _ = r.due(100.0);
        let s = r.stats();
        // 10 packets fall into the outage, about 2 % of the rest.
        assert!(s.up.lost >= 10 && s.up.lost <= 25, "{s:?}");
    }
}
