//! The broadcast as it was before the riders' places and bytes were shared
//! (stage O12a), word for word: a full sort by distance and an encoding of
//! every rider for every connection. In the crate's tests every broadcast
//! with compact clients is also made this way and compared byte for byte
//! ([`check`], from `GameServer::compact_snapshots`).

use std::collections::{BTreeMap, BTreeSet};

use ocw_core::RiderId;
use ocw_protocol::v1::{self, server_message::Msg as S};
use ocw_protocol::{encode, server_message};
use prost::Message;

use super::WRAPPER_BYTES;
use crate::compact::{FAR_EVERY, FAR_M, MAX_PART_BYTES};
use crate::{ConnectionId, GameServer};

/// What the comparisons of a server covered.
#[derive(Debug, Default, Clone, Copy)]
pub struct Checked {
    pub broadcasts: usize,
    /// Of those, one message for everyone.
    pub common: usize,
    /// Messages compared.
    pub messages: usize,
}

/// What a broadcast was made from.
pub struct Inputs<'a> {
    pub snapshot: v1::Snapshot,
    pub echoes: &'a [(RiderId, RiderId)],
    pub own_weather: &'a BTreeMap<ConnectionId, v1::SessionWeather>,
    pub infos: Vec<Vec<u8>>,
    pub clock_due: bool,
    pub weather_due: bool,
    pub own_due: BTreeSet<ConnectionId>,
}

/// Compares what the server made of `i` (the messages for everyone, and
/// for single connections) with the reference.
pub fn check(
    server: &mut GameServer,
    i: &Inputs,
    out: &[Vec<u8>],
    directed: &[(ConnectionId, Vec<u8>)],
) {
    let (want_out, want) = broadcast(server, i);
    let tick = i.snapshot.server_tick;
    assert_eq!(out, want_out, "tick {tick}: for everyone");
    assert_eq!(directed.len(), want.len(), "tick {tick}: messages");
    for (k, (got, want)) in directed.iter().zip(&want).enumerate() {
        assert_eq!(got, want, "tick {tick}: message {k}");
    }
    let c = &mut server.fanout.checked;
    c.broadcasts += 1;
    c.common += usize::from(!out.is_empty());
    c.messages += out.len() + directed.len();
}

type Messages = (Vec<Vec<u8>>, Vec<(ConnectionId, Vec<u8>)>);

fn broadcast(server: &GameServer, i: &Inputs) -> Messages {
    let snapshot = &i.snapshot;
    let (echoes, own_weather, infos) = (i.echoes, i.own_weather, &i.infos);
    let (clock_due, weather_due, own_due) = (i.clock_due, i.weather_due, &i.own_due);
    let compact_base = v1::Snapshot {
        riders: Vec::new(),
        clock: snapshot.clock.filter(|_| clock_due),
        weather: snapshot.weather.clone().filter(|_| weather_due),
        ..snapshot.clone()
    };
    let compact_riders: Vec<v1::RiderUpdate> = snapshot
        .riders
        .iter()
        .cloned()
        .map(ocw_protocol::compact_update)
        .collect();
    // Only compact clients, no Echo rider and one piece: the same
    // snapshot for everyone, broadcast (one encoding).
    if echoes.is_empty()
        && (own_weather.is_empty() || (!weather_due && own_due.is_empty()))
        && server.riders.keys().all(|c| server.compact.is_compact(*c))
    {
        let whole = v1::Snapshot {
            riders: compact_riders.clone(),
            ..compact_base.clone()
        };
        if whole.encoded_len() + 4 <= MAX_PART_BYTES {
            let mut out = infos.clone();
            out.push(encode(&server_message(S::Snapshot(whole))));
            return (out, Vec::new());
        }
    }
    let all = server.session.snapshot();
    let full = echoes
        .is_empty()
        .then(|| encode(&server_message(S::Snapshot(snapshot.clone()))));
    let place = |id: u32| -> Option<[f64; 2]> {
        let r = all.iter().find(|r| r.id.0 == id)?;
        let p = server.session.track(r.id).sample(r.state.distance).position;
        Some([p[0], p[2]])
    };
    let mut directed = Vec::new();
    for (conn, rider) in &server.riders {
        let mine: Vec<v1::RiderUpdate> = echoes
            .iter()
            .filter(|(_, owner)| owner == rider)
            .filter_map(|(e, _)| all.iter().find(|r| r.id == *e))
            .map(|r| v1::RiderUpdate {
                echo: true,
                // Its owner's restarts (spec 6.1).
                restarts: server.session.restarts(r.id),
                ..ocw_protocol::quantize(r)
            })
            .collect();
        let weather = own_weather.get(conn);
        if !server.compact.is_compact(*conn) {
            match &full {
                Some(bytes) if mine.is_empty() && weather.is_none() => {
                    directed.push((*conn, bytes.clone()))
                }
                _ => {
                    let mut own = snapshot.clone();
                    own.riders.extend(mine);
                    if let Some(w) = weather {
                        own.weather = Some(w.clone());
                    }
                    directed.push((*conn, encode(&server_message(S::Snapshot(own)))));
                }
            }
            continue;
        }
        directed.extend(infos.iter().map(|b| (*conn, b.clone())));
        // The receiver's own rider and Echo first, then by distance.
        let me = place(rider.0);
        let mut riders = compact_riders.clone();
        riders.extend(mine);
        let dist = |u: &v1::RiderUpdate| -> f64 {
            if u.rider_id == rider.0 || u.echo {
                return -1.0;
            }
            match (me, place(u.rider_id)) {
                (Some(a), Some(b)) => (a[0] - b[0]).hypot(a[1] - b[1]),
                _ => f64::MAX,
            }
        };
        // The connection's own weather, when it is due.
        let own_base;
        let base = match weather {
            Some(w) if weather_due || own_due.contains(conn) => {
                own_base = v1::Snapshot {
                    weather: Some(w.clone()),
                    ..compact_base.clone()
                };
                &own_base
            }
            _ => &compact_base,
        };
        for part in split(base, riders, dist) {
            directed.push((*conn, encode(&server_message(S::Snapshot(part)))));
        }
    }
    (Vec::new(), directed)
}

fn split(
    base: &v1::Snapshot,
    mut riders: Vec<v1::RiderUpdate>,
    dist: impl Fn(&v1::RiderUpdate) -> f64,
) -> Vec<v1::Snapshot> {
    let whole = v1::Snapshot {
        riders: riders.clone(),
        ..base.clone()
    };
    if whole.encoded_len() + WRAPPER_BYTES <= MAX_PART_BYTES {
        return vec![whole];
    }
    let round = base.server_tick / u64::from(ocw_core::TICKS_PER_BROADCAST);
    let mut keyed: Vec<(f64, v1::RiderUpdate)> = riders.drain(..).map(|u| (dist(&u), u)).collect();
    keyed.retain(|(d, u)| *d <= FAR_M || (round + u64::from(u.rider_id)).is_multiple_of(FAR_EVERY));
    keyed.sort_by(|a, b| a.0.total_cmp(&b.0));
    // The session's state (clock, weather, traffic …) goes in the first
    // part only; the others carry the tick and their riders.
    let bare = v1::Snapshot {
        server_tick: base.server_tick,
        human_riders: base.human_riders,
        collisions: base.collisions,
        chaotic_bots: base.chaotic_bots,
        damage: base.damage,
        traffic: base.traffic,
        ..Default::default()
    };
    let mut parts: Vec<v1::Snapshot> = Vec::new();
    let mut cur = v1::Snapshot {
        riders: Vec::new(),
        ..base.clone()
    };
    for (_, u) in keyed {
        // The rider's bytes, its field tag and length, and the part number.
        let len = u.encoded_len() + 3;
        if !cur.riders.is_empty() && cur.encoded_len() + len + WRAPPER_BYTES + 6 > MAX_PART_BYTES {
            parts.push(std::mem::replace(&mut cur, bare.clone()));
        }
        cur.riders.push(u);
    }
    parts.push(cur);
    let n = parts.len() as u32;
    for (i, p) in parts.iter_mut().enumerate() {
        p.part = i as u32;
        p.parts = n;
    }
    parts
}
