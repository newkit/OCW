//! The snapshots of one broadcast for every connection (spec 6.2.1 T2,
//! *The broadcast with many riders*): what each app gets is its own – its
//! riders by distance, split into datagrams –, but what is worked out per
//! rider is worked out once:
//!
//! - every rider's place is sampled once and every rider's update encoded
//!   once ([`Records`]); a connection's messages are those bytes copied in
//!   its order, with the tick before and the session's state after them;
//! - the order comes from one pass over all places and one radix sort of
//!   integer keys per connection. No spatial grid: a snapshot carries every rider
//!   within [`FAR_M`] and a fifth of the others, so there is little a grid
//!   could leave out, and the pass is the cheap part.
//!
//! The scratch lists are the server's, kept from broadcast to broadcast
//! (their size grows with the riders, nothing is kept per connection); a
//! connection's only allocations are its messages.

use ocw_core::{RiderId, TICKS_PER_BROADCAST};
use ocw_protocol::v1;
use prost::Message;
use prost::encoding::{WireType, encode_key, encode_varint, encoded_len_varint, uint32};

use crate::compact::{FAR_EVERY, FAR_M, MAX_PART_BYTES};

#[cfg(test)]
pub(crate) mod reference;
#[cfg(test)]
mod replay;

/// What the `ServerMessage` around a snapshot adds (its oneof tag and
/// length; bytes).
const WRAPPER_BYTES: usize = 4;
/// `ServerMessage.snapshot`, `Snapshot.riders`, `.part` and `.parts`.
const SNAPSHOT_FIELD: u32 = crate::wire::SERVER_SNAPSHOT_FIELD;
const RIDERS_FIELD: u32 = 2;
const PART_FIELD: u32 = 10;
const PARTS_FIELD: u32 = 11;

/// Riders' updates, each encoded once as a `Snapshot.riders` entry.
#[derive(Debug, Default)]
pub(crate) struct Records {
    bytes: Vec<u8>,
    /// Where each entry ends in `bytes`.
    ends: Vec<usize>,
}

impl Records {
    pub fn push(&mut self, u: &v1::RiderUpdate) {
        prost::encoding::message::encode(RIDERS_FIELD, u, &mut self.bytes);
        self.ends.push(self.bytes.len());
    }

    pub fn len(&self) -> usize {
        self.ends.len()
    }

    /// Drops the entries from the `n`th on.
    pub fn truncate(&mut self, n: usize) {
        self.ends.truncate(n);
        self.bytes.truncate(self.ends.last().map_or(0, |e| *e));
    }

    fn last(&self) -> &[u8] {
        let start = self.ends.len().checked_sub(2).map_or(0, |p| self.ends[p]);
        &self.bytes[start..]
    }
}

/// The bytes of an entry kept in its [`Slot`]: most are 20 – 45.
const INLINE: usize = 52;

/// An entry as [`Fanout::receiver`] copies it: a whole slot at a time
/// (a fixed size, no call), or from `start` in the records if it is
/// longer.
#[derive(Debug, Clone, Copy)]
struct Slot {
    bytes: [u8; INLINE],
    start: u32,
    /// The entry's length, and its update's own.
    len: u32,
    update: u32,
}

/// `base`'s fields after the riders, encoded: with the tick before and the
/// riders between them the bytes of the whole snapshot (protobuf writes a
/// message's fields by number: the tick is 1, the riders 2). `base` has no
/// riders and no part numbers.
pub(crate) fn state_bytes(base: v1::Snapshot) -> Vec<u8> {
    debug_assert!(base.riders.is_empty() && base.part == 0 && base.parts == 0);
    v1::Snapshot {
        server_tick: 0,
        ..base
    }
    .encode_to_vec()
}

/// The scratch of the broadcasts (see the module's text).
#[derive(Debug, Default)]
pub(crate) struct Fanout {
    /// The compact updates of the riders everybody sees, by rider id, and
    /// while a receiver's messages are made its Echo riders after them.
    records: Records,
    slots: Vec<Slot>,
    /// The riders of `records`: id, place (x, z; m), and whether this
    /// broadcast is a far one's turn.
    ids: Vec<u32>,
    x: Vec<f64>,
    z: Vec<f64>,
    turn: Vec<bool>,
    /// The encoded tick, and the state of a snapshot's later parts.
    tick: Vec<u8>,
    later: Vec<u8>,
    /// One receiver's riders as sort keys: the squared distance (`f32`
    /// bits, rising with it), then the place in `records`; and the other
    /// half of the radix sort.
    keys: Vec<u64>,
    spare: Vec<u64>,
    /// Its riders before the sorted ones (its own, its Echo rider) and
    /// after them.
    order: Vec<u32>,
    /// Their entries in that order, and where each part ends in them.
    body: Vec<u8>,
    cuts: Vec<usize>,
    /// What the tests' comparison with the first version saw.
    #[cfg(test)]
    pub checked: reference::Checked,
}

impl Fanout {
    /// Starts a broadcast: `base` as the compact snapshots carry it (no
    /// riders).
    pub fn begin(&mut self, base: &v1::Snapshot) {
        self.records.truncate(0);
        self.slots.clear();
        self.ids.clear();
        self.x.clear();
        self.z.clear();
        self.turn.clear();
        self.tick.clear();
        prost::encoding::uint64::encode(1, &base.server_tick, &mut self.tick);
        if base.server_tick == 0 {
            self.tick.clear();
        }
        // The session's state (clock, weather …) goes in the first part
        // only; the others carry the tick and their riders.
        self.later = state_bytes(v1::Snapshot {
            human_riders: base.human_riders,
            collisions: base.collisions,
            chaotic_bots: base.chaotic_bots,
            damage: base.damage,
            traffic: base.traffic,
            ..Default::default()
        });
    }

    /// Adds a rider everybody sees (in the order of the ids).
    pub fn rider(&mut self, u: &v1::RiderUpdate) {
        debug_assert!(self.ids.last().is_none_or(|l| *l < u.rider_id));
        self.add(u);
        self.ids.push(u.rider_id);
    }

    fn add(&mut self, u: &v1::RiderUpdate) {
        self.records.push(u);
        let entry = self.records.last();
        let mut bytes = [0; INLINE];
        if let Some(b) = bytes.get_mut(..entry.len()) {
            b.copy_from_slice(entry);
        }
        self.slots.push(Slot {
            bytes,
            start: (self.records.bytes.len() - entry.len()) as u32,
            len: entry.len() as u32,
            update: u.encoded_len() as u32,
        });
    }

    /// The bytes of a snapshot with every rider in one piece, if it fits.
    pub fn whole(&self, state: &[u8]) -> Option<Vec<u8>> {
        let len = self.tick.len() + self.records.bytes.len() + state.len();
        (len + WRAPPER_BYTES <= MAX_PART_BYTES)
            .then(|| self.message(&[&self.records.bytes, state], len))
    }

    /// A full snapshot for an older app: `riders` encoded and `state`.
    pub fn full(&self, riders: &Records, state: &[u8]) -> Vec<u8> {
        let len = self.tick.len() + riders.bytes.len() + state.len();
        self.message(&[&riders.bytes, state], len)
    }

    /// The encoded `ServerMessage` of a snapshot of `len` bytes: the tick,
    /// then `rest`.
    fn message(&self, rest: &[&[u8]], len: usize) -> Vec<u8> {
        let mut out = self.open(len);
        for r in rest {
            out.extend_from_slice(r);
        }
        out
    }

    fn open(&self, len: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(1 + encoded_len_varint(len as u64) + len);
        encode_key(SNAPSHOT_FIELD, WireType::LengthDelimited, &mut out);
        encode_varint(len as u64, &mut out);
        out.extend_from_slice(&self.tick);
        out
    }

    /// The places of the riders added (needed once a snapshot is split),
    /// in their order.
    pub fn places(&mut self, server_tick: u64, places: impl Iterator<Item = [f64; 2]>) {
        for [x, z] in places {
            self.x.push(x);
            self.z.push(z);
        }
        debug_assert_eq!(self.x.len(), self.ids.len());
        let round = server_tick / u64::from(TICKS_PER_BROADCAST);
        self.turn.extend(
            self.ids
                .iter()
                .map(|id| (round + u64::from(*id)).is_multiple_of(FAR_EVERY)),
        );
    }

    /// The messages of one receiver (spec 6.2.1 T2), each to `send`: its
    /// own rider first, then `mine` (its Echo rider), then the others by
    /// distance from it, riders equally far by their ids; one piece (by
    /// id) when it fits [`MAX_PART_BYTES`], else as many parts as needed,
    /// each a valid `Snapshot` of the same tick; the riders farther than
    /// [`FAR_M`] only every [`FAR_EVERY`]th snapshot, round-robin.
    /// `state`: [`state_bytes`] of what the first part carries.
    pub fn receiver(
        &mut self,
        me: RiderId,
        mine: &[v1::RiderUpdate],
        state: &[u8],
        mut send: impl FnMut(Vec<u8>),
    ) {
        let n = self.ids.len();
        for u in mine {
            self.add(u);
        }
        if let Some(bytes) = self.whole(state) {
            send(bytes);
        } else {
            let own = self.ids.binary_search(&me.0).ok();
            self.order.clear();
            self.order.extend(own.map(|i| i as u32));
            self.order.extend(n as u32..self.records.len() as u32);
            self.by_distance(own);
            self.cut(state.len());
            self.parts(state, send);
        }
        self.records.truncate(n);
        self.slots.truncate(n);
    }

    /// Adds the other riders this receiver gets now to `order`, nearest
    /// first.
    fn by_distance(&mut self, own: Option<usize>) {
        const FAR2: f64 = FAR_M * FAR_M;
        let Some(own) = own else {
            // Without a place of its own everyone is far from it.
            let turn = self.turn.iter().enumerate().filter(|(_, t)| **t);
            self.order.extend(turn.map(|(i, _)| i as u32));
            return;
        };
        let (mx, mz) = (self.x[own], self.z[own]);
        self.keys.clear();
        self.keys.resize(self.ids.len(), 0);
        let mut n = 0;
        for (i, ((x, z), turn)) in self.x.iter().zip(&self.z).zip(&self.turn).enumerate() {
            let (dx, dz) = (mx - x, mz - z);
            let d2 = dx * dx + dz * dz;
            let near = if (d2 - FAR2).abs() < 1e-3 {
                dx.hypot(dz) <= FAR_M
            } else {
                d2 < FAR2
            };
            self.keys[n] = (u64::from((d2 as f32).to_bits()) << 32) | i as u64;
            n += usize::from((near | turn) & (i != own));
        }
        self.keys.truncate(n);
        sort_nearly(&mut self.keys, &mut self.spare);
        // The rest of the way: by the key, and where two distances round
        // to the same or the next `f32` by the exact distance, then by id.
        for j in 1..n {
            let mut p = j;
            while p > 0 && self.before(own, self.keys[p], self.keys[p - 1]) {
                self.keys.swap(p, p - 1);
                p -= 1;
            }
        }
        self.order.extend(self.keys.iter().map(|k| *k as u32));
    }

    /// Whether the rider of key `a` comes before that of `b`.
    fn before(&self, own: usize, a: u64, b: u64) -> bool {
        if (a >> 32).abs_diff(b >> 32) <= 1 {
            self.nearer(own, a as u32, b as u32)
        } else {
            a < b
        }
    }

    /// Whether rider `a` comes before `b` for the receiver `own`.
    fn nearer(&self, own: usize, a: u32, b: u32) -> bool {
        let to = |i: u32| {
            let i = i as usize;
            (self.x[own] - self.x[i], self.z[own] - self.z[i])
        };
        let (pa, pb) = (to(a), to(b));
        if pa == pb {
            return a < b;
        }
        pa.0.hypot(pa.1)
            .total_cmp(&pb.0.hypot(pb.1))
            .then(a.cmp(&b))
            .is_lt()
    }

    /// Copies the entries of `order` to `body` and cuts them into parts,
    /// the first with `state` bytes of the session's state.
    fn cut(&mut self, state: usize) {
        // Room for a whole slot after the last entry.
        let most = self.records.bytes.len() + INLINE;
        if self.body.len() < most {
            self.body.resize(most, 0);
        }
        self.cuts.clear();
        let (mut at, mut start) = (0, 0);
        let mut state = self.tick.len() + state;
        for i in &self.order {
            let slot = &self.slots[*i as usize];
            let len = slot.len as usize;
            // The rider's bytes, its field tag and length, and the part
            // numbers.
            let with = state + at - start + slot.update as usize + 3 + WRAPPER_BYTES + 6;
            if at > start && with > MAX_PART_BYTES {
                self.cuts.push(at);
                start = at;
                state = self.tick.len() + self.later.len();
            }
            if len <= INLINE {
                self.body[at..at + INLINE].copy_from_slice(&slot.bytes);
            } else {
                let from = slot.start as usize;
                self.body[at..at + len].copy_from_slice(&self.records.bytes[from..from + len]);
            }
            at += len;
        }
        self.cuts.push(at);
    }

    /// The parts' messages.
    fn parts(&self, state: &[u8], mut send: impl FnMut(Vec<u8>)) {
        let parts = self.cuts.len() as u32;
        let mut start = 0;
        for (part, end) in self.cuts.iter().enumerate() {
            let part = part as u32;
            let state = if part == 0 { state } else { &self.later };
            // Part 0 is protobuf's default: not written.
            let number = if part == 0 {
                0
            } else {
                uint32::encoded_len(PART_FIELD, &part)
            };
            let numbers = number + uint32::encoded_len(PARTS_FIELD, &parts);
            let mut out = self.open(self.tick.len() + end - start + state.len() + numbers);
            out.extend_from_slice(&self.body[start..*end]);
            out.extend_from_slice(state);
            if part > 0 {
                uint32::encode(PART_FIELD, &part, &mut out);
            }
            uint32::encode(PARTS_FIELD, &parts, &mut out);
            send(out);
            start = *end;
        }
    }
}

/// Sorts distance keys by their upper bits: two passes of a radix sort
/// over the `f32`'s exponent and first eight digits, which leaves only
/// riders within 0.4 % of each other's squared distance in the order they
/// came (a few steps for the caller's insertion sort). Few keys: by all
/// their bits. `spare`: scratch.
fn sort_nearly(keys: &mut Vec<u64>, spare: &mut Vec<u64>) {
    if keys.len() < 96 {
        keys.sort_unstable();
        return;
    }
    let digit = |k: u64, pass: usize| (k >> (47 + 8 * pass)) as u8 as usize;
    let mut starts = [[0u32; 256]; 2];
    for k in keys.iter() {
        starts[0][digit(*k, 0)] += 1;
        starts[1][digit(*k, 1)] += 1;
    }
    spare.clear();
    spare.resize(keys.len(), 0);
    for (pass, starts) in starts.iter_mut().enumerate() {
        let mut sum = 0;
        for s in starts.iter_mut() {
            sum += std::mem::replace(s, sum);
        }
        for k in keys.iter() {
            let at = &mut starts[digit(*k, pass)];
            spare[*at as usize] = *k;
            *at += 1;
        }
        std::mem::swap(keys, spare);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_protocol::{decode_server, v1::server_message::Msg as S};
    use std::collections::BTreeMap;

    fn update(id: u32) -> v1::RiderUpdate {
        v1::RiderUpdate {
            rider_id: id,
            distance_cm: id * 1000,
            speed_mm_s: 11_111,
            lateral_offset_cm: -120,
            heading_mrad: 3,
            power_w: 250,
            ..Default::default()
        }
    }

    /// The parts rider `me` gets at `tick`, the riders 1 … at `places`.
    fn parts(tick: u64, me: u32, places: &[[f64; 2]]) -> Vec<v1::Snapshot> {
        let base = v1::Snapshot {
            server_tick: tick,
            human_riders: 3,
            ..Default::default()
        };
        let mut f = Fanout::default();
        f.begin(&base);
        for id in 1..=places.len() as u32 {
            f.rider(&update(id));
        }
        f.places(tick, places.iter().copied());
        let mut out = Vec::new();
        f.receiver(RiderId(me), &[], &state_bytes(base), |b| {
            assert!(b.len() <= MAX_PART_BYTES, "{}", b.len());
            assert_eq!(b.capacity(), b.len(), "one allocation of the exact size");
            match decode_server(&b) {
                Ok(S::Snapshot(s)) => out.push(s),
                other => panic!("{other:?}"),
            }
        });
        out
    }

    fn ids(parts: &[v1::Snapshot]) -> Vec<u32> {
        parts
            .iter()
            .flat_map(|p| p.riders.iter().map(|u| u.rider_id))
            .collect()
    }

    #[test]
    fn a_small_snapshot_goes_in_one_piece() {
        let places: Vec<[f64; 2]> = (0..10).map(|i| [f64::from(10 - i), 0.0]).collect();
        let p = parts(100, 4, &places);
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].parts, 0, "unsplit: no part numbers");
        assert_eq!(p[0].human_riders, 3);
        assert_eq!(ids(&p), (1..=10).collect::<Vec<_>>(), "by id");
    }

    #[test]
    fn a_large_snapshot_is_split_nearest_first_and_far_riders_take_turns() {
        // 100 riders 10 m apart: 60 within 500 m of the first ten's
        // middle, 40 farther.
        let places: Vec<[f64; 2]> = (1..=100).map(|i| [f64::from(i) * 10.0, 0.0]).collect();
        let dist = |id: u32| (f64::from(id) - 10.0).abs() * 10.0;
        let mut seen: BTreeMap<u32, u32> = BTreeMap::new();
        for k in 0..10u64 {
            let tick = 1000 + k * 5;
            let got = parts(tick, 10, &places);
            assert!(got.len() > 1);
            for (i, p) in got.iter().enumerate() {
                assert_eq!((p.part, p.parts), (i as u32, got.len() as u32));
                assert_eq!(p.server_tick, tick);
            }
            let order = ids(&got);
            assert_eq!(order[0], 10, "the own rider first");
            for w in order.windows(2) {
                let (a, b) = (dist(w[0]), dist(w[1]));
                assert!(a < b || (a == b && w[0] < w[1]), "{w:?}");
            }
            for id in 1..=60 {
                assert!(order.contains(&id), "near rider {id} in every snapshot");
            }
            for id in order {
                *seen.entry(id).or_default() += 1;
            }
        }
        // The far ones twice a second (10 snapshots = 1 s).
        for id in 61..=100 {
            assert_eq!(seen[&id], 2, "rider {id}");
        }
    }

    /// Riders equally far from the receiver come by their ids, also those
    /// on one spot and those mirrored; nearly equal distances (closer than
    /// the sort key resolves) by the distance itself.
    #[test]
    fn riders_equally_far_come_by_their_ids() {
        let mut places = vec![[0.0, 0.0]];
        for i in 0..60u32 {
            places.push(match i % 6 {
                0 => [30.0, 40.0],
                1 => [-40.0, 30.0],
                2 => [50.0, 0.0],
                // Farther by less than 1 nm, a later one by less.
                3 => [50.0 + 1e-9 / f64::from(i), 0.0],
                4 => [0.0, 0.0],
                _ => [300.0, 400.0],
            });
        }
        let order = ids(&parts(100, 1, &places));
        let mut want: Vec<u32> = (2..=61).collect();
        let d = |id: u32| {
            let p = places[id as usize - 1];
            p[0].hypot(p[1])
        };
        want.sort_by(|a, b| d(*a).total_cmp(&d(*b)).then(a.cmp(b)));
        assert_eq!(order[0], 1);
        assert_eq!(order[1..], want);
        // Exactly 500 m is near: in every snapshot.
        assert!(order.contains(&7) && order.contains(&61));
    }

    /// The radix sort and the steps after it, against a plain sort: many
    /// riders in a tight bunch, far and near, on lines and on one spot.
    #[test]
    fn many_riders_come_in_the_order_of_a_plain_sort() {
        let mut seed = 7u64;
        let mut next = |m: u64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 33) % m
        };
        for (spread, step) in [
            (400, 1.0),
            (20_000, 0.01),
            (300, 0.0001),
            (3, 1.0),
            (4000, 1.0),
        ] {
            let places: Vec<[f64; 2]> = (0..700)
                .map(|_| {
                    [
                        next(spread) as f64 * step + 90.0,
                        next(spread) as f64 * step,
                    ]
                })
                .collect();
            for me in [1, 350, 700] {
                let d = |id: u32| {
                    let (a, b) = (places[me as usize - 1], places[id as usize - 1]);
                    (a[0] - b[0]).hypot(a[1] - b[1])
                };
                let mut want: Vec<u32> = (1..=700)
                    .filter(|id| *id != me && (d(*id) <= FAR_M || (20 + id) % 5 == 0))
                    .collect();
                want.sort_by(|a, b| d(*a).total_cmp(&d(*b)).then(a.cmp(b)));
                want.insert(0, me);
                assert_eq!(ids(&parts(100, me, &places)), want, "{spread} {step} {me}");
            }
        }
    }

    /// A receiver without a rider in the list: everyone is far.
    #[test]
    fn without_a_place_of_its_own_everyone_is_far() {
        let places = vec![[0.0, 0.0]; 100];
        let order = ids(&parts(100, 999, &places));
        assert_eq!(order, (1..=100).filter(|i| i % 5 == 0).collect::<Vec<_>>());
    }
}
