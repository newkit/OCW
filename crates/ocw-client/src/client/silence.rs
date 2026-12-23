//! While the server is not heard (spec 6.2.1 *The group rides on in a
//! drop*): everybody rides on there with their last power, so the client
//! rides its copies of the others on with the server's physics
//! ([`ocw_sim::bunch`]). The own prediction then drafts, avoids and
//! touches riders who are about where the server has them, and they are
//! drawn there. (Before, they rolled out to a stand after a second, and
//! autodrive braked the own rider to a stop behind them: 39 m behind its
//! place on the server after 5 s.)

use std::collections::BTreeMap;
use std::sync::Arc;

use ocw_core::{RiderId, RiderProfile, SIM_DT};
use ocw_sim::RiderState;
use ocw_sim::bunch::{self, Member, Near, Rules};
use ocw_sim::freeride;
use ocw_sim::interpolation::Guess;
use ocw_world::Track;

use super::ClientCore;

/// The others are ridden on when the newest snapshot is this old (s):
/// before that their last speeds are as good (6.2.1 R3).
pub const SILENCE_S: f64 = 0.5;
/// So long after the server is heard again (s) a snapshot that comes
/// [`LATE_S`] late is one that waited in QUIC's buffer, not a slower
/// network: it moves no clock.
pub const RECOVERING_S: f64 = 3.0;
pub const LATE_S: f64 = 0.2;
/// The lateness taken into account at most (s).
const MAX_LATE_S: f64 = 3.0;
/// Riders this near the own rider (m), at most so many (the nearest),
/// draft and avoid each other; the rest rides on alone.
const GROUP_M: f64 = 150.0;
const GROUP_MOST: usize = 64;
/// The present weights are set this often (prediction steps: 10 Hz, as
/// snapshots come).
const WEIGHT_STEPS: u64 = 5;

/// The others ridden on since the server went silent.
#[derive(Debug, Clone, Default)]
pub(super) struct Silence {
    riders: BTreeMap<RiderId, Member>,
    /// The server tick they are at.
    tick: f64,
    /// Prediction steps ridden on.
    steps: u64,
}

impl Silence {
    pub fn rides(&self, id: RiderId) -> bool {
        self.riders.contains_key(&id)
    }
}

/// A rider among the group: its place and where it steers to.
struct Place {
    id: RiderId,
    near: Near,
    /// Where on the road graph it is (free ride).
    at: Option<(usize, bool, f64)>,
}

impl ClientCore {
    /// Whether snapshots that waited in a buffer may still come in at
    /// `now_s` (see [`RECOVERING_S`]).
    pub(super) fn recovering(&self, now_s: f64) -> bool {
        self.recovering_until
            .is_some_and(|u| now_s < u && now_s > u - 2.0 * RECOVERING_S)
    }

    /// A newer snapshot is read at `now_s`: after a silence the errors of
    /// the ride without the server are blended, however large
    /// ([`ocw_sim::smoothing::WIDE_S`]).
    pub(super) fn end_silence(&mut self, now_s: f64) {
        self.silence = None;
        if self.others_now_age_s < SILENCE_S || !self.sync.own_placed {
            return;
        }
        self.recovering_until = Some(now_s + RECOVERING_S);
        self.sync.own_offset.open_wide(now_s);
        for (id, _) in &self.others_now {
            self.others_offset.entry(*id).or_default().open_wide(now_s);
        }
    }

    /// How late (s) the snapshot of `tick` came at `arrival_s` when it
    /// waited in a buffer during a drop, else 0.
    pub(super) fn late_after_drop(&self, tick: u64, arrival_s: f64, now_s: f64) -> f64 {
        if !self.recovering(now_s) || !self.playback.started() {
            return 0.0;
        }
        let late = self
            .playback
            .server_now_s(arrival_s)
            .map_or(0.0, |s| s - tick as f64 * SIM_DT);
        if late > LATE_S {
            late.min(MAX_LATE_S)
        } else {
            0.0
        }
    }

    /// One prediction step of the others while the server is silent, `me`
    /// the own state before the step.
    pub(super) fn ride_others_on(
        &mut self,
        me: &RiderState,
        weather: Option<&ocw_sim::weather::WeatherPhysics>,
    ) {
        if self.others_now_age_s < SILENCE_S || !self.playback.started() {
            return;
        }
        let mut silence = match self.silence.take() {
            Some(s) => s,
            None => self.begin_silence(),
        };
        // Bumped into by the own rider in this step (predicted).
        for (id, r) in self.predictor.other_responses() {
            if let Some(m) = silence.riders.get_mut(id) {
                m.state.distance += r.ds;
                m.state.lateral_offset += r.dd;
                m.state.speed = r.speed.unwrap_or(m.state.speed);
                m.state.heading = r.heading.unwrap_or(m.state.heading);
            }
        }
        self.extend_others_paths(&silence);
        let group = self.group_places(&silence, me);
        let rules = Rules {
            weather,
            loop_m: (self.free.is_none() && self.route.is_loop()).then(|| self.route.length()),
            avoid: self.collisions.mode().on(),
            overtake_left: ocw_sim::avoid::overtake_left(
                self.free.as_ref().is_some_and(|f| f.net.keep_left),
            ),
        };
        for (id, m) in &mut silence.riders {
            let d = m.state.distance;
            let path = self.free.as_ref().map(|f| f.others.get(id));
            let track: &dyn Track = match path {
                Some(Some(p)) => &**p,
                Some(None) => continue,
                None => &self.route,
            };
            let near: Vec<Near> = if group.iter().any(|p| p.id == *id) {
                group
                    .iter()
                    .filter(|p| p.id != *id)
                    .filter_map(|p| match path.flatten() {
                        Some(mine) => {
                            let (e, f, o) = p.at?;
                            let distance = mine.distance_of(e, f, o, d)?;
                            Some(Near { distance, ..p.near })
                        }
                        None => Some(p.near),
                    })
                    .collect()
            } else {
                Vec::new()
            };
            bunch::tick(m, track, &near, &rules);
        }
        silence.tick += 1.0;
        silence.steps += 1;
        self.ridden_places(&silence);
        // Who is near the own rider changes meanwhile: drawn nearer to the
        // present or to the past by it as with every snapshot (6.2.1 Q3),
        // not all at once after the drop.
        if silence.steps.is_multiple_of(WEIGHT_STEPS) {
            self.update_weights(self.clock_s);
        }
        self.silence = Some(silence);
    }

    /// Everybody who may be guessed, from where they are guessed now, with
    /// the power, bike and line of their last snapshot.
    fn begin_silence(&mut self) -> Silence {
        let tick = self.stats.last_snapshot_tick as f64 + self.others_now_age_s / SIM_DT;
        let riders = self
            .others_now
            .iter()
            .map(|(id, _)| *id)
            .filter(|id| {
                Some(*id) != self.echo_rider
                    && !self.off_now.contains_key(id)
                    && matches!(self.guess(*id), Guess::Extrapolate { .. })
            })
            .filter_map(|id| {
                let track: &dyn Track = match &self.free {
                    Some(f) => &**f.others.get(&id)?,
                    None => &self.route,
                };
                let at = self.others.sample_one(id, tick, &|id| self.guess(id))?;
                let bike = self.looks.get(&id).map(|l| l.0).unwrap_or_default();
                let weight = RiderProfile::default().rider_mass_kg;
                let power = self.names.get(&id).map_or(0.0, |n| n.1);
                let profile = RiderProfile::curated(bike, weight);
                Some((id, Member::new(at.state, profile, power, track)))
            })
            .collect();
        let s = Silence {
            riders,
            tick,
            steps: 0,
        };
        self.ridden_places(&s);
        s
    }

    /// Free ride: the others' paths go on beyond what the server had
    /// locked when it was last heard – at a junction the own path passes
    /// the same way with the own exit (a group stays together), else with
    /// the default one. What the server took replaces it with its next
    /// path update.
    fn extend_others_paths(&mut self, silence: &Silence) {
        let Some(fr) = &mut self.free else { return };
        let mut own_exits = None;
        for (id, m) in &silence.riders {
            let Some(path) = fr.others.get_mut(id) else {
                continue;
            };
            let (d, v) = (m.state.distance, m.state.speed);
            if !path.needs_extend_lead(d, v, 0.0) {
                continue;
            }
            let own = own_exits.get_or_insert_with(|| {
                fr.own
                    .as_ref()
                    .map(|p| p.junctions_locked())
                    .unwrap_or_default()
            });
            let arrival = path.arrival();
            Arc::make_mut(path).extend_locking(d, v, 0.0, &mut |j| {
                own.iter()
                    .find(|(o, _, _, a)| o.vertex == j.vertex && Some(*a) == arrival)
                    .map(|(o, _, i, _)| (o.exits[*i].edge, o.exits[*i].forward))
                    .and_then(|(edge, forward)| {
                        j.exits
                            .iter()
                            .position(|e| e.edge == edge && e.forward == forward)
                    })
                    .unwrap_or_else(|| freeride::exit_index(j, None))
            });
        }
    }

    /// The riders of the group (see [`GROUP_M`]) with the own one, at the
    /// start of the step.
    fn group_places(&self, silence: &Silence, me: &RiderState) -> Vec<Place> {
        let track = self.track();
        let here = track.sample(me.distance).position;
        let mut near: Vec<(f64, Place)> = Vec::new();
        for (id, st) in &self.others_now {
            if self.flying_others.contains(id)
                || self.off_now.contains_key(id)
                || Some(*id) == self.echo_rider
            {
                continue;
            }
            let path = self.free.as_ref().map(|f| f.others.get(id));
            let theirs: &dyn Track = match path {
                Some(Some(p)) => &**p,
                Some(None) => continue,
                None => &self.route,
            };
            let member = silence.riders.get(id);
            let st = member.map_or(*st, |m| m.state);
            let p = theirs.sample(st.distance).position;
            let away = (p[0] - here[0]).hypot(p[2] - here[2]);
            if away > GROUP_M {
                continue;
            }
            let at = path.flatten().and_then(|p| p.locate(st.distance));
            near.push((
                away,
                Place {
                    id: *id,
                    near: Near {
                        distance: st.distance,
                        lateral_m: st.lateral_offset,
                        target_m: member.map_or(st.lateral_offset, |m| m.target_m(theirs)),
                        speed: st.speed,
                        fallen: self.collisions.crashed(*id),
                    },
                    at,
                },
            ));
        }
        if near.len() > GROUP_MOST {
            near.sort_by(|a, b| a.0.total_cmp(&b.0));
            near.truncate(GROUP_MOST);
        }
        let mut out: Vec<Place> = near.into_iter().map(|(_, p)| p).collect();
        if let Some(id) = self.rider_id
            && self.predictor.off_road().is_none()
        {
            let line = ocw_sim::ride::line(track, me.distance);
            out.push(Place {
                id,
                near: Near {
                    distance: me.distance,
                    lateral_m: me.lateral_offset,
                    target_m: self
                        .avoid
                        .pass_m
                        .or(self.lateral_target.map(|t| line + t))
                        .filter(|_| self.lean.is_none())
                        .unwrap_or(me.lateral_offset),
                    speed: me.speed,
                    fallen: false,
                },
                at: self
                    .free
                    .as_ref()
                    .and_then(|f| f.own.as_ref())
                    .and_then(|p| p.locate(me.distance)),
            });
        }
        out
    }

    /// Where the group is now: for the next step and for drawing it.
    fn ridden_places(&mut self, silence: &Silence) {
        for (id, st) in &mut self.others_now {
            if let Some(m) = silence.riders.get(id) {
                *st = m.state;
            }
        }
        let states = silence.riders.iter().map(|(id, m)| (*id, m.state));
        self.others.ride_on(silence.tick, states.collect());
    }
}
