//! The road traffic on a network that grows and drops blocks (spec 4.7.5
//! *Road traffic on a lean network*), and where it may appear and vanish.
//!
//! - **[`TrafficSim::network_changed`]:** a lean ride holds the 8 km road
//!   blocks around its riders; a block comes 4 km ahead and goes 10 km
//!   behind, and every road keeps its index. The simulation looks only at
//!   the roads that came or went: their rules, bounds and junctions; the
//!   vehicles drive on, and the routes that ended at the edge of the loaded
//!   land go on into the new block.
//! - **In sight** ([`SIGHT_M`] around a rider, 600 m):
//!   nothing appears there and nothing vanishes: a vehicle at the end of
//!   a dead-end road or at the edge of the land turns round there.
//! - **[`BubbleGrid`]:** which bubbles reach a place, for many riders
//!   spread over a region.
//! - **[`Shares`]:** riders far apart share the session's vehicles: a
//!   group of riders in a town does not take them all from the one on a
//!   pass 100 km away.

use std::collections::HashMap;

use ocw_world::RoadNetwork;

use super::{Bubble, Step, TrafficSim, bus, live, routing};

/// How far a rider sees vehicles come and go (m) …
pub const SIGHT_M: f64 = 600.0;
/// … at most this much of a (small) bubble's radius.
const SIGHT: f64 = 0.4;

/// How far the rider of bubble `b` sees vehicles come and go (m).
fn sight(b: &Bubble) -> f64 {
    (SIGHT * b.radius).min(SIGHT_M)
}

/// Whether a rider sees `p`.
pub fn in_sight(bubbles: &[Bubble], p: [f64; 2]) -> bool {
    bubbles.iter().any(|b| {
        let (dx, dz) = (p[0] - b.center[0], p[1] - b.center[1]);
        dx * dx + dz * dz < sight(b) * sight(b)
    })
}

/// Whether `b` is (nearly) where a rider arrived.
pub(super) fn arrived_at(arrived: &[Bubble], b: &Bubble) -> bool {
    arrived.iter().any(|a| {
        let (dx, dz) = (a.center[0] - b.center[0], a.center[1] - b.center[1]);
        dx * dx + dz * dz < 200.0 * 200.0
    })
}

/// The cells roads and bubbles are found by (m).
const CELL_M: f64 = 500.0;
/// Riders this near one another share one bubble when there are many (m).
const THIN_M: f64 = 100.0;
/// … that is more than this many.
const THIN_ABOVE: usize = 8;

fn cell(v: f64) -> i32 {
    (v / CELL_M).floor() as i32
}

/// The cells a box covers.
fn cells(lo: [f64; 2], hi: [f64; 2]) -> impl Iterator<Item = (i32, i32)> {
    let (x0, x1) = (cell(lo[0]), cell(hi[0]));
    let (z0, z1) = (cell(lo[1]), cell(hi[1]));
    (x0..=x1).flat_map(move |x| (z0..=z1).map(move |z| (x, z)))
}

/// The bounding box of a road (min x, min z, max x, max z).
pub(super) fn bounds_of(e: &ocw_world::graph::Edge) -> [f64; 4] {
    e.points.iter().fold(
        [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ],
        |b, p| {
            [
                b[0].min(p[0]),
                b[1].min(p[1]),
                b[2].max(p[0]),
                b[3].max(p[1]),
            ]
        },
    )
}

/// The roads by the cells their boxes cover.
#[derive(Debug, Default)]
pub(super) struct EdgeCells {
    map: HashMap<(i32, i32), Vec<u32>>,
}

impl EdgeCells {
    pub(super) fn add(&mut self, e: u32, b: &[f64; 4]) {
        if b[0] > b[2] {
            return;
        }
        for c in cells([b[0], b[1]], [b[2], b[3]]) {
            let list = self.map.entry(c).or_default();
            if !list.contains(&e) {
                list.push(e);
            }
        }
    }

    pub(super) fn remove(&mut self, e: u32, b: &[f64; 4]) {
        if b[0] > b[2] {
            return;
        }
        for c in cells([b[0], b[1]], [b[2], b[3]]) {
            if let Some(list) = self.map.get_mut(&c) {
                list.retain(|&x| x != e);
                if list.is_empty() {
                    self.map.remove(&c);
                }
            }
        }
    }

    /// The roads whose box meets a bubble, by growing index.
    pub(super) fn near(&self, bubbles: &[Bubble], bounds: &[[f64; 4]]) -> Vec<u32> {
        let mut hit = vec![false; bounds.len()];
        let mut out = Vec::new();
        for bb in bubbles {
            let (c, r) = (bb.center, bb.radius);
            for k in cells([c[0] - r, c[1] - r], [c[0] + r, c[1] + r]) {
                for &e in self.map.get(&k).map_or(&[][..], Vec::as_slice) {
                    if hit[e as usize] {
                        continue;
                    }
                    let b = &bounds[e as usize];
                    let dx = c[0].clamp(b[0], b[2]) - c[0];
                    let dz = c[1].clamp(b[1], b[3]) - c[1];
                    if dx * dx + dz * dz <= r * r {
                        hit[e as usize] = true;
                        out.push(e);
                    }
                }
            }
        }
        out.sort_unstable();
        out
    }
}

/// The bubbles without those of riders right beside another (only with
/// many riders: a bunch of fifty has the area of one).
pub(super) fn thinned(bubbles: &[Bubble]) -> Vec<Bubble> {
    if bubbles.len() <= THIN_ABOVE {
        return bubbles.to_vec();
    }
    let mut out: Vec<Bubble> = Vec::new();
    for b in bubbles {
        let near = |o: &Bubble| {
            let (dx, dz) = (o.center[0] - b.center[0], o.center[1] - b.center[1]);
            dx * dx + dz * dz < THIN_M * THIN_M && o.radius >= b.radius
        };
        if !out.iter().any(near) {
            out.push(*b);
        }
    }
    out
}

/// Which bubbles reach a place.
#[derive(Debug, Default)]
pub(super) struct BubbleGrid {
    bubbles: Vec<Bubble>,
    map: HashMap<(i32, i32), Vec<u32>>,
}

impl BubbleGrid {
    /// Bubbles found up to `margin` beyond their radius.
    pub(super) fn new(bubbles: Vec<Bubble>, margin: f64) -> Self {
        let mut map: HashMap<(i32, i32), Vec<u32>> = HashMap::new();
        for (i, b) in bubbles.iter().enumerate() {
            let (c, r) = (b.center, b.radius + margin);
            for k in cells([c[0] - r, c[1] - r], [c[0] + r, c[1] + r]) {
                map.entry(k).or_default().push(i as u32);
            }
        }
        Self { bubbles, map }
    }

    pub(super) fn bubbles(&self) -> &[Bubble] {
        &self.bubbles
    }

    /// The first bubble with `p` inside, enlarged by `margin`.
    pub(super) fn find(&self, p: [f64; 2], margin: f64) -> Option<usize> {
        self.map
            .get(&(cell(p[0]), cell(p[1])))?
            .iter()
            .map(|&i| i as usize)
            .find(|&i| routing::inside(&self.bubbles[i..=i], p, margin))
    }

    /// How much of a road with the box `b` lies in the bubbles (`All`: its
    /// whole box in one of them).
    pub(super) fn holds(&self, b: &[f64; 4]) -> bus::Within {
        let mid = [(b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0];
        let all = |i: &u32| {
            let o = &self.bubbles[*i as usize];
            let dx = (o.center[0] - b[0]).abs().max((o.center[0] - b[2]).abs());
            let dz = (o.center[1] - b[1]).abs().max((o.center[1] - b[3]).abs());
            dx * dx + dz * dz < o.radius * o.radius
        };
        match self.map.get(&(cell(mid[0]), cell(mid[1]))) {
            Some(near) if near.iter().any(all) => bus::Within::All,
            _ => bus::Within::Partly,
        }
    }

    pub(super) fn inside(&self, p: [f64; 2], margin: f64) -> bool {
        self.find(p, margin).is_some()
    }
}

/// How the riders' groups share the vehicles: riders whose bubbles
/// overlap are one group; while the session has vehicles left every group
/// gets what its roads ask for, and what the groups below an equal share
/// still lack is kept for them.
#[derive(Debug, Default)]
pub(super) struct Shares {
    /// Per bubble: its group.
    group: Vec<usize>,
    /// Vehicles per group.
    count: Vec<usize>,
}

impl Shares {
    pub(super) fn new(bubbles: &[Bubble]) -> Self {
        let mut group = vec![usize::MAX; bubbles.len()];
        // Neighbours by cells of a bubble's diameter.
        let size = bubbles.iter().map(|b| 2.0 * b.radius).fold(1.0, f64::max);
        let key = |b: &Bubble| {
            (
                (b.center[0] / size).floor() as i64,
                (b.center[1] / size).floor() as i64,
            )
        };
        let mut by: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
        for (i, b) in bubbles.iter().enumerate() {
            by.entry(key(b)).or_default().push(i);
        }
        let mut n = 0;
        for start in 0..bubbles.len() {
            if group[start] != usize::MAX {
                continue;
            }
            group[start] = n;
            let mut todo = vec![start];
            while let Some(i) = todo.pop() {
                let (b, (kx, kz)) = (&bubbles[i], key(&bubbles[i]));
                for x in kx - 1..=kx + 1 {
                    for z in kz - 1..=kz + 1 {
                        for &j in by.get(&(x, z)).map_or(&[][..], Vec::as_slice) {
                            let o = &bubbles[j];
                            let (dx, dz) = (o.center[0] - b.center[0], o.center[1] - b.center[1]);
                            let r = o.radius + b.radius;
                            if group[j] == usize::MAX && dx * dx + dz * dz < r * r {
                                group[j] = n;
                                todo.push(j);
                            }
                        }
                    }
                }
            }
            n += 1;
        }
        Self {
            group,
            count: vec![0; n],
        }
    }

    pub(super) fn groups(&self) -> usize {
        self.count.len()
    }

    /// Counts the vehicles at `places` again.
    pub(super) fn recount(
        &mut self,
        grid: &BubbleGrid,
        places: impl Iterator<Item = [f64; 2]>,
        margin: f64,
    ) {
        self.count.fill(0);
        for p in places {
            if let Some(b) = grid.find(p, margin) {
                self.count[self.group[b]] += 1;
            }
        }
    }

    /// Whether the group of bubble `b` may have one more of `max` vehicles
    /// (`total` there are).
    pub(super) fn room(&self, b: Option<usize>, total: usize, max: usize) -> bool {
        if total >= max {
            return false;
        }
        let n = self.count.len();
        let Some(g) = b.and_then(|b| self.group.get(b)).filter(|_| n > 1) else {
            return true;
        };
        let fair = max / n;
        if self.count[*g] < fair {
            return true;
        }
        let kept: usize = self.count.iter().map(|c| fair.saturating_sub(*c)).sum();
        total + kept < max
    }

    pub(super) fn add(&mut self, b: Option<usize>) {
        if let Some(g) = b.and_then(|b| self.group.get(b)) {
            self.count[*g] += 1;
        }
    }
}

/// Bus routes joined anew in one tick.
const ROUTES_A_TICK: usize = 2;

/// The metres before a route's end where the vehicle decides how to go on.
const DECIDE_M: f64 = 80.0;

/// Whether the vehicle is so close to the end of its route that it decides
/// how to go on.
pub(super) fn near_ways_end(net: &RoadNetwork, v: &super::Vehicle) -> bool {
    let last = v.f.route.len() - 1;
    v.pos.step >= last && super::kin::step_len(net, &v.f.route[last]) - v.pos.s <= DECIDE_M
}

impl TrafficSim {
    /// The network grew or dropped blocks (`net`:
    /// [`RoadNetwork::regrown`] of the one before, `changed`:
    /// [`RoadNetwork::changed_edges`]). Only the roads that came or went
    /// are looked at; the vehicles drive on. Vehicles whose way leads over
    /// a dropped road leave (none does while blocks go only far behind the
    /// riders); returns how many. Live road events are put on again by
    /// their edges ([`Self::set_live`] with the newly mapped ones follows).
    pub fn network_changed(&mut self, net: &RoadNetwork, changed: &[usize]) -> usize {
        debug_assert_eq!(net.fingerprint(), self.fingerprint, "another network");
        self.source.network_changed(net, changed);
        let edges = &net.graph().edges;
        let old = self.rules.len();
        for (e, edge) in edges.iter().enumerate().skip(old) {
            let r = self.source.edge_rule(net, e);
            self.rules.push(r);
            self.base.push(r);
            self.passing.push(self.source.passing(net, e));
            self.bounds.push(bounds_of(edge));
            self.edge_cells.add(e as u32, &self.bounds[e]);
            self.filled.push(false);
        }
        for &e in changed.iter().filter(|&&e| e < old) {
            let r = self.source.edge_rule(net, e);
            self.rules[e] = r;
            self.base[e] = r;
            self.passing[e] = self.source.passing(net, e);
            self.edge_cells.remove(e as u32, &self.bounds[e]);
            self.bounds[e] = bounds_of(&edges[e]);
            self.edge_cells.add(e as u32, &self.bounds[e]);
            self.filled[e] = false;
        }
        // Land that comes right where a rider is (a jump, a join far off):
        // nobody has seen its roads, they are filled at once.
        let came = |b: &Bubble| {
            let r = sight(b);
            changed.iter().any(|&e| {
                let q = &self.bounds[e];
                let dx = b.center[0].clamp(q[0], q[2].max(q[0])) - b.center[0];
                let dz = b.center[1].clamp(q[1], q[3].max(q[1])) - b.center[1];
                !edges[e].is_tombstone() && dx * dx + dz * dz < r * r
            })
        };
        let new: Vec<Bubble> = self.bubbles.iter().filter(|b| came(b)).copied().collect();
        self.arrived.extend(new);
        self.curves.grow(net);
        self.live
            .retain(|ev| !edges[ev.edge as usize].is_tombstone());
        for ev in &self.live {
            if changed.contains(&(ev.edge as usize)) {
                live::apply(&mut self.rules[ev.edge as usize], ev);
            }
        }
        let gone: Vec<u32> = self
            .vehicles
            .iter()
            .filter(|v| {
                v.f.route[v.pos.step.min(v.f.pos.step)..]
                    .iter()
                    .any(|st| edges[st.edge as usize].is_tombstone())
            })
            .map(|v| v.f.id)
            .collect();
        for id in &gone {
            self.remove(*id);
        }
        for v in &mut self.vehicles {
            // The land may go on now where the way ended, and the next
            // junction may have got its missing arms.
            v.final_route = false;
            v.ctrl_for.1 = usize::MAX;
        }
        // One still being joined is of the network before: begun anew.
        self.line_build = None;
        self.lines_stale = true;
        self.rebubble = true;
        self.rates_at = None;
        gone.len()
    }

    /// The bus lines on a network that grew: joined anew over the next
    /// ticks, [`ROUTES_A_TICK`] routes each, then taken at once. The old
    /// ones serve until then (their roads keep their indices).
    pub(super) fn build_lines(&mut self, net: &RoadNetwork) {
        if self.line_build.is_none() {
            if !std::mem::take(&mut self.lines_stale) {
                return;
            }
            self.line_build = Some(Default::default());
        }
        if let Some(b) = &mut self.line_build
            && b.step(net, &self.base, self.cfg.seed, ROUTES_A_TICK)
            && let Some(b) = self.line_build.take()
        {
            self.take_lines(b);
        }
    }

    /// The new bus lines, the buses on the old ones kept: each
    /// goes on on the line of its relation that has its road; one whose
    /// line is not there any more drives on as other traffic does.
    fn take_lines(&mut self, b: bus::LineBuild) {
        if b.lines.is_empty() && self.lines.is_empty() {
            return;
        }
        let old = std::mem::replace(&mut self.lines, b.lines);
        self.line_counts = b.counts;
        self.rebubble = true;
        self.bus_spans = vec![Vec::new(); self.lines.len()];
        for v in &mut self.vehicles {
            let Some(b) = v.bus.as_deref_mut() else {
                continue;
            };
            let was = &old[b.line as usize];
            let at = b.base + v.pos.step;
            let here = v.f.route[v.pos.step];
            let on = (here.edge as usize, here.forward);
            let next = self.lines.iter().enumerate().find_map(|(i, l)| {
                if l.relation != was.relation {
                    return None;
                }
                // The place on the line nearest to the old one (a line may
                // use a road twice).
                let k = (0..l.steps.len())
                    .filter(|&k| l.steps[k] == on)
                    .min_by_key(|k| k.abs_diff(at))?;
                (k >= v.pos.step).then_some((i, k))
            });
            match next {
                Some((i, k)) => {
                    let l = &self.lines[i];
                    let stop = was.stops.get(b.next_stop).map(|s| s.stop);
                    let x = l.start[k] + v.pos.s;
                    b.line = i as u32;
                    b.base = k - v.pos.step;
                    b.next_stop = l
                        .stops
                        .iter()
                        .position(|s| Some(s.stop) == stop && s.at > x - 30.0)
                        .unwrap_or_else(|| l.stops.partition_point(|s| s.at < x));
                }
                None => {
                    v.bus = None;
                    v.shift_to = 0.0;
                }
            }
        }
        // The departures out are known by line and piece.
        let index = |li: u32| {
            let was = old.get(li as usize)?;
            self.lines
                .iter()
                .position(|l| l.id == was.id && l.relation == was.relation)
                .map(|i| i as u32)
        };
        self.bus_seen = std::mem::take(&mut self.bus_seen)
            .into_iter()
            .filter_map(|((li, d), v)| Some(((index(li)?, d), v)))
            .collect();
        self.bus_pending.clear();
    }

    /// How a vehicle whose route ends ahead goes on where the walk found
    /// nothing: decided only close to the end (the block beyond may come,
    /// a rider may come near). In a rider's sight it turns round (a dead
    /// end, the edge of the land); elsewhere the way ends (`final_route`).
    pub(super) fn at_ways_end(
        &self,
        net: &RoadNetwork,
        v: &mut super::Vehicle,
        bubbles: &[Bubble],
        factor: f64,
    ) -> Vec<Step> {
        if !near_ways_end(net, v) {
            return Vec::new();
        }
        let st = v.f.route[v.f.route.len() - 1];
        let (e, back) = (st.edge as usize, !st.forward);
        let end = net.end_vertex(e, st.forward);
        let p = net.graph().vertices[end.0 as usize];
        if in_sight(bubbles, p) && self.rules[e].allows(v.f.class, back) {
            return vec![routing::make_step(&self.rules, v.f.class, e, back, factor)];
        }
        v.final_route = true;
        Vec::new()
    }

    /// The vehicles counted per group of riders again.
    pub(super) fn recount_shares(&mut self, net: &RoadNetwork) {
        if self.shares.groups() < 2 {
            return;
        }
        let places: Vec<[f64; 2]> = self
            .vehicles
            .iter()
            .filter_map(|v| {
                let st = v.f.route.get(v.pos.step)?;
                let g = net.geometry(st.edge as usize);
                let s = if st.forward {
                    v.pos.s
                } else {
                    g.length() - v.pos.s
                };
                let p = g.point_at(s);
                Some([p[0], p[2]])
            })
            .collect();
        let margin = self.cfg.margin_m + 50.0;
        self.shares
            .recount(&self.bubble_grid, places.into_iter(), margin);
    }
}
