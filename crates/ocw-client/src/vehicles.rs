//! The road vehicles on the client (spec 14 Phase 18, 18E T5; Q3 (a)):
//! the server sends each vehicle near the rider once as its plan and then
//! only its changes (`TrafficUpdate`); [`ClientVehicles`] keeps one
//! `ocw_sim::traffic::PlanFollower` per vehicle – the same code the
//! server runs beside it – and extrapolates them on the server's clock,
//! so every client of a session sees the same vehicles at the same tick.
//!
//! A change can come after the client has driven the vehicle past the
//! change's tick: the follower takes the change's state and is driven on
//! to now. The step in the drawn position this makes is not shown at
//! once: it is blended out over [`BLEND_S`] (an offset that fades), so a
//! vehicle never jumps by more than a few centimetres a frame; only an
//! error above [`SNAP_M`] (a vehicle that was somewhere else entirely)
//! is taken at once.
//!
//! On a lean grid ride (spec 4.7.5 *Road traffic on a lean network*) the
//! app holds only the road blocks around its rider, in its own order: a
//! route's roads come by their ids, and a vehicle is driven on the part of
//! its route that is loaded ([`Way`]); when blocks come or go
//! ([`ClientVehicles::grow`]) every vehicle drives on.
//!
//! Road traffic is a desktop thing (Q9 (b)): the browser's client is made
//! with [`ClientVehicles::set_shown`] off and ignores the updates.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use ocw_protocol::v1;
use ocw_protocol::vehicles::{change_from_wire, spawn_from_wire};
use ocw_render::traffic::{Indicator, RoadUnder, VehicleCue, VehicleCueKind, VehicleView};
use ocw_sim::traffic::{
    Curves, EdgeRule, Motion, PlanChange, PlanFollower, Step, Tick, lateral_offset, world,
};
use ocw_world::RoadNetwork;
use ocw_world::graph::EdgeId;

/// A correction is blended out over about this long (s).
pub const BLEND_S: f64 = 0.3;
/// A correction larger than this is taken at once (m).
pub const SNAP_M: f64 = 25.0;
/// Indicators go on this far before a turn (m; or 4 s at the speed).
pub const INDICATE_M: f64 = 40.0;
/// A cue is in the view this long after it came (s).
pub const CUE_KEEP_S: f64 = 3.0;

/// The side of a turn from heading `h1` into `h2` (x, z unit vectors):
/// more than 30° to either side sets the indicator.
pub fn turn_side(h1: [f64; 2], h2: [f64; 2]) -> Indicator {
    // The right of h1 (the lanes' convention: `[-h.z, h.x]`).
    let right = [-h1[1], h1[0]];
    let side = h2[0] * right[0] + h2[1] * right[1];
    if side > 0.5 {
        Indicator::Right
    } else if side < -0.5 {
        Indicator::Left
    } else {
        Indicator::Off
    }
}

/// What the client has of one vehicle besides its follower.
#[derive(Debug, Clone, Copy, Default)]
struct Blend {
    /// The drawn position minus the follower's at `at_s` (x, z).
    offset: [f64; 2],
    at_s: f64,
}

impl Blend {
    fn at(&self, now_s: f64) -> [f64; 2] {
        let age = (now_s - self.at_s).max(0.0);
        // A smooth fade to zero: (1 − x)² over BLEND_S.
        let k = (1.0 - age / BLEND_S).max(0.0);
        let k = k * k;
        [self.offset[0] * k, self.offset[1] * k]
    }
}

/// Where a vehicle is drawn.
struct Placed {
    pos: [f64; 3],
    heading: [f64; 2],
    lateral: f64,
    road: RoadUnder,
}

/// Counters for tests and `net.stats`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct VehicleStats {
    pub updates: u64,
    pub spawns: u64,
    pub changes: u64,
    pub despawns: u64,
    pub resets: u64,
    /// The largest correction seen (m) and how many were snapped.
    pub max_correction_m: f64,
    pub snapped: u64,
    /// Updates for another graph, ignored.
    pub foreign: u64,
    /// The vehicles' cues received (honks, passes, closing in; T7).
    pub cues: u64,
}

/// A vehicle's whole route as the server sent it, where its roads came by
/// their ids: the follower has only the stretch around the vehicle that is
/// loaded here.
#[derive(Debug, Clone, Default)]
struct Way {
    steps: Vec<Step>,
    /// The roads' ids (empty: the server's indices are this app's).
    ids: Vec<u64>,
    /// The number of the first step ([`ocw_sim::traffic::Plan::base`]).
    base: u32,
    /// The state the server sent last, for a vehicle that met the end of
    /// the loaded land here and not on the server.
    sent: Option<PlanChange>,
    /// Its place is not loaded here: not driven, not drawn.
    hidden: bool,
    /// The follower's route ends where the loaded land does.
    cut: bool,
}

impl Way {
    /// A longer route (it replaces the last step, [`PlanChange::extend`]).
    fn extend(&mut self, steps: &[Step], ids: &[u64]) {
        if steps.is_empty() {
            return;
        }
        self.steps.pop();
        self.steps.extend_from_slice(steps);
        if !self.ids.is_empty() {
            self.ids.pop();
            self.ids.extend_from_slice(ids);
            // One entry a step, whatever came.
            self.ids.resize(self.steps.len(), 0);
        }
    }

    /// Puts the loaded stretch around the follower's place into `f`: the
    /// way back as far as it is loaded, and ahead. `step`: the vehicle's
    /// step since its spawn.
    fn fit(&mut self, f: &mut PlanFollower, step: u32, net: &RoadNetwork) {
        if self.ids.is_empty() {
            return;
        }
        let at = (step.saturating_sub(self.base) as usize).min(self.steps.len() - 1);
        let find = |k: usize| net.edge_index(EdgeId(self.ids[k])).map(|e| e as u32);
        self.hidden = find(at).is_none();
        if self.hidden {
            return;
        }
        // A little behind is enough: a long vehicle's rear.
        const BEHIND: usize = 4;
        let mut first = at;
        while first > 0 && at - first < BEHIND && find(first - 1).is_some() {
            first -= 1;
        }
        f.route.clear();
        for k in first..self.steps.len() {
            let Some(edge) = find(k) else {
                break;
            };
            f.route.push(Step {
                edge,
                ..self.steps[k]
            });
        }
        self.cut = first + f.route.len() < self.steps.len();
        f.base = self.base + first as u32;
        f.pos.step = at - first;
    }
}

struct Inner {
    net: Arc<RoadNetwork>,
    curves: Curves,
    rules: BTreeMap<usize, EdgeRule>,
    followers: Vec<PlanFollower>,
    /// The followers' whole routes, by vehicle.
    ways: BTreeMap<u32, Way>,
    blends: BTreeMap<u32, Blend>,
    dt: f64,
    /// Traffic tick minus the session's tick (the server's clock).
    offset: i64,
}

/// The road vehicles near the rider.
pub struct ClientVehicles {
    shown: bool,
    inner: Option<Mutex<Inner>>,
    stats: VehicleStats,
    /// A route course's road as the traffic's network (the server makes
    /// the same: `ocw_sim::traffic::world::route_network`).
    route_net: Option<(String, Arc<RoadNetwork>)>,
    /// The vehicles' cues for this rider (honks, passes, one closing in),
    /// numbered, with the client time they came; kept [`CUE_KEEP_S`].
    cues: Vec<VehicleCue>,
    cue_seq: u64,
}

impl Default for ClientVehicles {
    fn default() -> Self {
        Self {
            shown: true,
            inner: None,
            stats: VehicleStats::default(),
            route_net: None,
            cues: Vec::new(),
            cue_seq: 0,
        }
    }
}

impl Inner {
    fn new(net: Arc<RoadNetwork>) -> Self {
        Self {
            curves: Curves::new(&net),
            net,
            rules: BTreeMap::new(),
            followers: Vec::new(),
            ways: BTreeMap::new(),
            blends: BTreeMap::new(),
            dt: 0.02,
            offset: 0,
        }
    }

    fn rule(&mut self, e: usize) -> EdgeRule {
        let net = &self.net;
        *self.rules.entry(e).or_insert_with(|| {
            let edge = net.edge(e);
            world::edge_rule(&net.road_rules().edge(edge), edge.class)
        })
    }

    /// Drives every follower to `tick`.
    fn advance(&mut self, tick: Tick) {
        for i in 0..self.followers.len() {
            self.drive(i, tick);
        }
    }

    /// Drives follower `i` to `tick` (one whose place is not loaded waits).
    fn drive(&mut self, i: usize, tick: Tick) {
        let f = &mut self.followers[i];
        if f.tick < tick && self.ways.get(&f.id).is_none_or(|w| !w.hidden) {
            f.advance_to(&self.net, &self.curves, tick, self.dt);
        }
    }

    /// The vehicles on `net`, this network grown or with blocks dropped:
    /// each route's roads are found again. A vehicle that had come to the
    /// end of the loaded land goes on from the state the server sent last.
    fn grow(&mut self, net: Arc<RoadNetwork>) {
        self.curves.grow(&net);
        let changed = net.changed_edges(&self.net);
        for e in &changed {
            self.rules.remove(e);
        }
        self.net = net;
        for f in &mut self.followers {
            let Some(w) = self.ways.get_mut(&f.id) else {
                continue;
            };
            let (was_hidden, was_cut) = (w.hidden, w.cut);
            let step = f.base + f.pos.step as u32;
            // Braking for the end of the land: not what the server does.
            let short = was_cut && f.pos.step + 3 >= f.route.len();
            let now = f.tick;
            match w.sent.clone().filter(|_| was_hidden || short) {
                Some(sent) => {
                    w.fit(f, sent.step, &self.net);
                    if !w.hidden {
                        f.apply(&sent);
                        if !was_hidden {
                            f.advance_to(&self.net, &self.curves, now, self.dt);
                        }
                    }
                }
                None => w.fit(f, step, &self.net),
            }
        }
    }

    /// The road `along` metres ahead of follower `i` on its way (behind
    /// where negative): the edge, its direction and the metres from its
    /// `from` vertex; clamped at the way's ends.
    fn spot(&self, i: usize, along: f64) -> Option<(usize, bool, f64)> {
        let f = &self.followers[i];
        let len = |k: usize| {
            let e = f.route.get(k)?.edge as usize;
            Some(self.net.geometry(e).length())
        };
        let (mut k, mut s) = (f.pos.step, f.pos.s + along);
        while s < 0.0 && k > 0 {
            k -= 1;
            s += len(k)?;
        }
        while k + 1 < f.route.len() && s > len(k)? {
            s -= len(k)?;
            k += 1;
        }
        let (l, st) = (len(k)?, f.route.get(k)?);
        let s = s.clamp(0.0, l);
        let s = if st.forward { s } else { l - s };
        Some((st.edge as usize, st.forward, s))
    }

    /// Where follower `i` is drawn: its point on the drawn road (x, y, z),
    /// heading, lateral offset and the road under it. `frac`: how far into
    /// the next tick; `off`: the correction being blended out (x, z).
    fn place(&mut self, i: usize, frac: f64, off: [f64; 2]) -> Option<Placed> {
        let f = &self.followers[i];
        if self.ways.get(&f.id).is_some_and(|w| w.hidden) {
            return None;
        }
        let (lane, shift, class) = (f.lane, f.shift, f.class);
        let ended = f.ended || f.motion == Motion::Stopped;
        // Within the tick: on along the way at the speed.
        let ahead = if ended { 0.0 } else { f.v * frac * self.dt };
        let (e, forward, s) = self.spot(i, ahead)?;
        let g = self.net.geometry(e);
        let len = g.length();
        let p = g.point_at(s);
        let (a, b) = (
            g.point_at((s - 1.0).max(0.0)),
            g.point_at((s + 1.0).min(len)),
        );
        let mut h = ocw_world::network::unit([b[0] - a[0], b[2] - a[2]]);
        if !forward {
            h = [-h[0], -h[1]];
        }
        let width = self.net.edge(e).width_m;
        let keep_left = self.net.keep_left;
        let rule = self.rule(e);
        // The lane, less T4's shift towards the centreline (passing a rider).
        let lateral =
            (lateral_offset(&rule, width, lane) - shift) * if keep_left { -1.0 } else { 1.0 };
        let right = [-h[1], h[0]];
        let q = [
            p[0] + right[0] * lateral + off[0],
            p[2] + right[1] * lateral + off[1],
        ];
        // Its wheels stand on the road that is drawn under it – the
        // junctions' surfaces where one is drawn, and the road beside the
        // follower's place while a correction is blended out – as the
        // riders' do.
        let ahead = ahead + off[0] * h[0] + off[1] * h[1];
        let height = |along: f64, side: f64| -> Option<f64> {
            let (e, _, s) = self.spot(i, ahead + along)?;
            let at = [
                q[0] + h[0] * along + right[0] * side,
                q[1] + h[1] * along + right[1] * side,
            ];
            Some(self.net.surface_height(e, s, at))
        };
        let (reach, half) = RoadUnder::reach(class);
        let y = height(0.0, 0.0)?;
        let rel = |along: f64, side: f64| height(along, side).map(|h| (h - y) as f32);
        let road = RoadUnder {
            reach_m: reach as f32,
            ahead: rel(reach, 0.0)?,
            behind: rel(-reach, 0.0)?,
            half_m: half as f32,
            right: rel(0.0, half)?,
            left: rel(0.0, -half)?,
        };
        Some(Placed {
            pos: [q[0], y, q[1]],
            heading: h,
            lateral,
            road,
        })
    }

    /// The indicator of follower `i` (spec 18E T7): pulling out to pass
    /// or back in (T4's shift), else a turn of more than ~30° at the end
    /// of its step within [`INDICATE_M`] (or 4 s at its speed).
    fn indicator(&self, i: usize) -> Indicator {
        let f = &self.followers[i];
        if f.ended {
            return Indicator::Off;
        }
        let (towards_centre, towards_kerb) = if self.net.keep_left {
            (Indicator::Right, Indicator::Left)
        } else {
            (Indicator::Left, Indicator::Right)
        };
        if (f.shift_to - f.shift).abs() > 0.05 {
            return if f.shift_to > f.shift {
                towards_centre
            } else {
                towards_kerb
            };
        }
        let (Some(st), Some(next)) = (f.route.get(f.pos.step), f.route.get(f.pos.step + 1)) else {
            return Indicator::Off;
        };
        let len = ocw_sim::traffic::kin::step_len(&self.net, st);
        if len - f.pos.s > INDICATE_M.max(4.0 * f.v) {
            return Indicator::Off;
        }
        let dir = |e: u32, forward: bool, at_end: bool| {
            let g = self.net.geometry(e as usize);
            let l = g.length();
            let d = 2.0f64.min(l);
            // Along the driving direction at the step's end or start.
            let (a, b) = match (forward, at_end) {
                (true, true) => (l - d, l),
                (true, false) => (0.0, d),
                (false, true) => (d, 0.0),
                (false, false) => (l, l - d),
            };
            let (p, q) = (g.point_at(a), g.point_at(b));
            ocw_world::network::unit([q[0] - p[0], q[2] - p[2]])
        };
        let h1 = dir(st.edge, st.forward, true);
        let h2 = dir(next.edge, next.forward, false);
        turn_side(h1, h2)
    }

    fn xz(&mut self, i: usize) -> Option<[f64; 2]> {
        self.place(i, 0.0, [0.0; 2]).map(|p| [p.pos[0], p.pos[2]])
    }

    fn index(&self, id: u32) -> Result<usize, usize> {
        self.followers.binary_search_by_key(&id, |f| f.id)
    }
}

impl ClientVehicles {
    /// Whether this client keeps and shows road vehicles (the browser:
    /// off, Q9 (b)).
    pub fn set_shown(&mut self, on: bool) {
        self.shown = on;
        if !on {
            self.inner = None;
        }
    }

    pub fn shown(&self) -> bool {
        self.shown
    }

    pub fn stats(&self) -> VehicleStats {
        self.stats
    }

    /// The vehicles kept now.
    pub fn len(&self) -> usize {
        self.inner
            .as_ref()
            .map_or(0, |m| m.lock().map_or(0, |i| i.followers.len()))
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The traffic's network of a route course without a road graph.
    pub fn route_network(&mut self, route: &ocw_world::Route) -> Arc<RoadNetwork> {
        match &self.route_net {
            Some((id, n)) if id == route.id() => n.clone(),
            _ => {
                let n = Arc::new(world::route_network(route));
                self.route_net = Some((route.id().to_owned(), n.clone()));
                n
            }
        }
    }

    /// The network the client rides grew or dropped road blocks
    /// ([`RoadNetwork::regrown`], spec 4.7.5): the vehicles drive on on it.
    pub fn grow(&mut self, net: &Arc<RoadNetwork>) {
        if let Some(inner) = self.inner.as_mut().and_then(|m| m.get_mut().ok())
            && !Arc::ptr_eq(&inner.net, net)
        {
            inner.grow(net.clone());
        }
    }

    /// Forgets every vehicle (a world change, a new session).
    pub fn clear(&mut self) {
        self.inner = None;
    }

    /// The traffic tick at the session tick `server_tick` (`None` before
    /// the first update).
    pub fn tick_at(&self, server_tick: f64) -> Option<f64> {
        let m = self.inner.as_ref()?.lock().ok()?;
        Some(server_tick + m.offset as f64)
    }

    /// One update from the server, received at client time `now_s`, with
    /// the client's estimate of the session's tick then. `net`: the graph
    /// the client rides (updates for another are ignored).
    pub fn on_update(
        &mut self,
        u: &v1::TrafficUpdate,
        net: Option<&Arc<RoadNetwork>>,
        server_tick_now: f64,
        now_s: f64,
    ) {
        if !self.shown {
            return;
        }
        self.stats.updates += 1;
        let Some(net) = net else {
            self.stats.foreign += 1;
            return;
        };
        if u.graph_hash != 0 && u.graph_hash != net.fingerprint() {
            self.stats.foreign += 1;
            return;
        }
        if u.reset {
            self.stats.resets += 1;
        }
        self.cues.retain(|c| now_s - c.at_s <= CUE_KEEP_S);
        for c in &u.cues {
            let kind = match v1::TrafficCueKind::try_from(c.kind) {
                Ok(v1::TrafficCueKind::Honk) => VehicleCueKind::Honk,
                Ok(v1::TrafficCueKind::Passed) => VehicleCueKind::Passed,
                Ok(v1::TrafficCueKind::Approaching) => VehicleCueKind::Approaching {
                    seconds: f64::from(c.seconds),
                },
                _ => continue,
            };
            self.cue_seq += 1;
            self.stats.cues += 1;
            self.cues.push(VehicleCue {
                seq: self.cue_seq,
                vehicle: c.vehicle,
                kind,
                at_s: now_s,
            });
        }
        let same_world = |i: &Inner| i.net.fingerprint() == net.fingerprint();
        let fresh = u.reset
            || self
                .inner
                .as_ref()
                .is_none_or(|m| !m.lock().is_ok_and(|i| same_world(&i)));
        if fresh {
            self.inner = Some(Mutex::new(Inner::new(net.clone())));
        } else {
            self.grow(net);
        }
        let Some(m) = self.inner.as_mut() else {
            return;
        };
        let Ok(inner) = m.get_mut() else {
            return;
        };
        if u.step_ms > 0 {
            inner.dt = f64::from(u.step_ms) / 1000.0;
        }
        inner.offset = u.tick as i64 - u.server_tick as i64;
        // Where the client is on the traffic's clock now (never behind the
        // update: it was made at `tick`).
        let now_tick =
            ((server_tick_now + inner.offset as f64).floor().max(0.0) as Tick).max(u.tick);
        for id in &u.despawns {
            if let Ok(i) = inner.index(*id) {
                inner.followers.remove(i);
                inner.ways.remove(id);
                inner.blends.remove(id);
                self.stats.despawns += 1;
            }
        }
        for c in &u.changes {
            let Some((mut c, ids)) = change_from_wire(c, u.tick) else {
                continue;
            };
            let Ok(i) = inner.index(c.id) else {
                continue;
            };
            inner.drive(i, now_tick);
            let before = inner.xz(i);
            if let Some(w) = inner.ways.get_mut(&c.id) {
                let extend = std::mem::take(&mut c.extend);
                w.extend(&extend, &ids);
                w.fit(&mut inner.followers[i], c.step, &inner.net);
                w.sent = Some(c.clone());
            }
            inner.followers[i].apply(&c);
            inner.drive(i, now_tick);
            let after = inner.xz(i);
            self.stats.changes += 1;
            if let (Some(b), Some(a)) = (before, after) {
                let blend = inner.blends.get(&c.id).map_or([0.0; 2], |x| x.at(now_s));
                let off = [b[0] + blend[0] - a[0], b[1] + blend[1] - a[1]];
                let d = (off[0] * off[0] + off[1] * off[1]).sqrt();
                self.stats.max_correction_m = self.stats.max_correction_m.max(d);
                if d > SNAP_M {
                    self.stats.snapped += 1;
                    inner.blends.remove(&c.id);
                } else if d > 1e-3 {
                    inner.blends.insert(
                        c.id,
                        Blend {
                            offset: off,
                            at_s: now_s,
                        },
                    );
                }
            }
        }
        for s in &u.spawns {
            let Some((p, ids)) = spawn_from_wire(s, u.tick) else {
                continue;
            };
            let mut f = PlanFollower::new(&p);
            inner.ways.remove(&p.id);
            if ids.is_empty() {
                // By index: right only where everyone numbers alike.
                if !net.whole_order()
                    || p.route.iter().any(|st| {
                        net.graph()
                            .edges
                            .get(st.edge as usize)
                            .is_none_or(|e| e.is_tombstone())
                    })
                {
                    self.stats.foreign += 1;
                    continue;
                }
            } else {
                let mut w = Way {
                    steps: p.route.clone(),
                    ids,
                    base: p.base,
                    sent: Some(PlanChange {
                        id: p.id,
                        tick: p.tick,
                        step: p.base,
                        s: p.s,
                        v: p.v,
                        lane: p.lane,
                        motion: p.motion,
                        shift: p.shift,
                        doors: p.doors,
                        extend: Vec::new(),
                    }),
                    ..Way::default()
                };
                w.fit(&mut f, p.base, &inner.net);
                inner.ways.insert(p.id, w);
            }
            let i = match inner.index(p.id) {
                Ok(i) => {
                    inner.followers[i] = f;
                    i
                }
                Err(i) => {
                    inner.followers.insert(i, f);
                    i
                }
            };
            inner.drive(i, now_tick);
            inner.blends.remove(&p.id);
            self.stats.spawns += 1;
        }
    }

    /// The vehicles for the renderer at client time `now_s`, the session's
    /// tick then being `server_tick_now` (fractional: between ticks).
    pub fn view(&self, server_tick_now: f64, now_s: f64) -> Vec<VehicleView> {
        let Some(m) = self.inner.as_ref() else {
            return Vec::new();
        };
        let Ok(mut inner) = m.lock() else {
            return Vec::new();
        };
        let t = (server_tick_now + inner.offset as f64).max(0.0);
        let tick = t.floor() as Tick;
        inner.advance(tick);
        let mut out = Vec::with_capacity(inner.followers.len());
        for i in 0..inner.followers.len() {
            let f = &inner.followers[i];
            let frac = (t - f.tick as f64).clamp(0.0, 1.0);
            let (id, class, look, lane, v) = (f.id, f.class, f.look, f.lane, f.v);
            let braking = match f.motion {
                Motion::Stopped => true,
                Motion::Accel { a, .. } => a < -0.3,
                Motion::Free => false,
            };
            let b = inner.blends.get(&id).map_or([0.0; 2], |x| x.at(now_s));
            let Some(p) = inner.place(i, frac, b) else {
                continue;
            };
            let indicator = inner.indicator(i);
            let (line, doors) = (inner.followers[i].line, inner.followers[i].doors);
            out.push(VehicleView {
                id,
                class,
                look,
                pos: p.pos,
                heading: p.heading,
                lateral: p.lateral,
                lane,
                speed: v,
                braking,
                indicator,
                line,
                doors,
                parked: false,
                stand: None,
                road: Some(p.road),
            });
        }
        out
    }

    /// The vehicles' cues of the last [`CUE_KEEP_S`] at client time
    /// `now_s` (oldest first).
    pub fn cues(&self, now_s: f64) -> Vec<VehicleCue> {
        self.cues
            .iter()
            .filter(|c| now_s - c.at_s <= CUE_KEEP_S)
            .copied()
            .collect()
    }

    /// The followers' positions (x, z) at traffic tick `tick`, without
    /// blending (tests: two clients see the same vehicles).
    pub fn positions_at(&self, tick: Tick) -> BTreeMap<u32, [f64; 2]> {
        let Some(m) = self.inner.as_ref() else {
            return BTreeMap::new();
        };
        let Ok(mut inner) = m.lock() else {
            return BTreeMap::new();
        };
        inner.advance(tick);
        (0..inner.followers.len())
            .filter_map(|i| Some((inner.followers[i].id, inner.xz(i)?)))
            .collect()
    }

    /// The traffic tick the followers are at (the latest).
    pub fn followers_tick(&self) -> Option<Tick> {
        let m = self.inner.as_ref()?.lock().ok()?;
        m.followers.iter().map(|f| f.tick).max()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turns_set_the_indicator_by_side() {
        let north = [0.0, -1.0];
        let east = [1.0, 0.0];
        let west = [-1.0, 0.0];
        // Driving north (−z) the right is +x (the lanes' convention).
        assert_eq!(turn_side(north, east), Indicator::Right);
        assert_eq!(turn_side(north, west), Indicator::Left);
        assert_eq!(turn_side(north, north), Indicator::Off);
        // A gentle bend of 20°: no indicator.
        let a = 20f64.to_radians();
        assert_eq!(turn_side(north, [a.sin(), -a.cos()]), Indicator::Off);
        // 45°: yes.
        let a = 45f64.to_radians();
        assert_eq!(turn_side(north, [a.sin(), -a.cos()]), Indicator::Right);
    }

    #[test]
    fn cues_are_numbered_and_kept_a_while() {
        let mut c = ClientVehicles::default();
        let net = Arc::new(world::route_network(&ocw_world::Route::test_loop()));
        let u = v1::TrafficUpdate {
            reset: true,
            step_ms: 20,
            graph_hash: net.fingerprint(),
            cues: vec![
                v1::TrafficCue {
                    vehicle: 4,
                    kind: v1::TrafficCueKind::Approaching as i32,
                    seconds: 3.5,
                },
                v1::TrafficCue {
                    vehicle: 4,
                    kind: v1::TrafficCueKind::Passed as i32,
                    seconds: 0.0,
                },
            ],
            ..Default::default()
        };
        c.on_update(&u, Some(&net), 0.0, 10.0);
        let cues = c.cues(10.5);
        assert_eq!(cues.len(), 2);
        assert!(cues[1].seq > cues[0].seq);
        assert_eq!(cues[0].kind, VehicleCueKind::Approaching { seconds: 3.5 });
        assert_eq!(c.stats().cues, 2);
        // Gone after CUE_KEEP_S.
        assert!(c.cues(10.0 + CUE_KEEP_S + 0.1).is_empty());
    }
}
