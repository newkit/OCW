//! Long side-by-side stretches cut every [`STRETCH_CUT_M`] at most (spec
//! 4.8.10 Q10 (a)): a place over [`MAX_EXTENT_M`] that has no through road
//! to cut at – two carriageways touching for hundreds of metres – is cut at
//! full-width mouth rows square to the roads, each on the plainest part of
//! its window: furthest from any junction (a surface, a vertex of degree 3
//! or more, an arm's mouth).
//!
//! The place's runs are sampled every metre and linked along each run (by
//! the step) and across to every touching sample of another run (at the
//! cost of the step's part along the road) or surface (at no cost), so
//! side-by-side carriageways get the same coordinate; the coordinate runs from one end of the place (a double sweep of Dijkstra)
//! and the cuts lie at the same coordinate on every run.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};

use super::*;

/// A sample of one member (index into the place's members).
#[derive(Clone, Copy)]
struct Sample {
    member: usize,
    s: f64,
    p: P2,
}

impl Env<'_> {
    /// The parts of `place` cut every [`STRETCH_CUT_M`] at most, with one
    /// [`Why::Limit`] per cut; `None` if it is not one connected stretch
    /// longer than that.
    pub(super) fn cut_stretch(&self, place: &Place) -> Option<(Vec<Place>, Vec<Apart>)> {
        let cx = self.cx;
        let g = cx.g;
        let half = |e: usize| g.edges[e].width_m / 2.0;
        let dir = |e: usize, s: f64| {
            let l = cx.len(e);
            let (a, b) = ((s - 0.5).max(0.0), (s + 0.5).min(l));
            let v = sub(cx.pos(e, b), cx.pos(e, a));
            let n = norm(v).max(1e-9);
            [v[0] / n, v[1] / n]
        };
        // Samples, per member in order.
        let mut samples: Vec<Sample> = Vec::new();
        let mut first: Vec<usize> = Vec::new();
        for (i, m) in place.members.iter().enumerate() {
            first.push(samples.len());
            let n = ((m.s1 - m.s0) / STEP_M).ceil().max(1.0) as usize;
            for k in 0..=n {
                let s = (m.s0 + k as f64 * (m.s1 - m.s0) / n as f64).min(m.s1);
                samples.push(Sample {
                    member: i,
                    s,
                    p: cx.pos(m.edge as usize, s),
                });
            }
        }
        first.push(samples.len());
        let ns = samples.len();
        let nodes = ns + place.surfaces.len();
        let mut adj: Vec<Vec<(usize, f64)>> = vec![Vec::new(); nodes];
        for i in 0..place.members.len() {
            for k in first[i]..first[i + 1] - 1 {
                let d = samples[k + 1].s - samples[k].s;
                adj[k].push((k + 1, d));
                adj[k + 1].push((k, d));
            }
        }
        // Across: touching samples of other members, and the surfaces.
        let mut grid: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
        for (k, q) in samples.iter().enumerate() {
            grid.entry((cell(q.p[0]), cell(q.p[1])))
                .or_default()
                .push(k);
        }
        for (k, q) in samples.iter().enumerate() {
            let ea = place.members[q.member].edge as usize;
            let (x, z) = (cell(q.p[0]), cell(q.p[1]));
            for dx in -1..=1 {
                for dz in -1..=1 {
                    for &j in grid.get(&(x + dx, z + dz)).into_iter().flatten() {
                        let r = &samples[j];
                        if j <= k || r.member == q.member {
                            continue;
                        }
                        let eb = place.members[r.member].edge as usize;
                        if norm(sub(q.p, r.p)) <= half(ea) + half(eb) + TOUCH_M {
                            // The step across costs its part along the
                            // road, so a zigzag between two carriageways
                            // is no shortcut.
                            let d = dir(ea, q.s);
                            let w = (d[0] * (r.p[0] - q.p[0]) + d[1] * (r.p[1] - q.p[1])).abs();
                            adj[k].push((j, w));
                            adj[j].push((k, w));
                        }
                    }
                }
            }
            for (i, &si) in place.surfaces.iter().enumerate() {
                let o = &self.surfaces[si as usize].outline;
                let m = o.len();
                let near = inside(o, q.p)
                    || (0..m).any(|j| seg_dist(q.p, o[j], o[(j + 1) % m]).0 <= half(ea) + TOUCH_M);
                if near {
                    adj[k].push((ns + i, 0.0));
                    adj[ns + i].push((k, 0.0));
                }
            }
        }
        let dist = |from: usize| -> Vec<f64> {
            let mut d = vec![f64::INFINITY; nodes];
            let mut heap = BinaryHeap::new();
            d[from] = 0.0;
            heap.push(Reverse((Ord64(0.0), from)));
            while let Some(Reverse((Ord64(du), u))) = heap.pop() {
                if du > d[u] {
                    continue;
                }
                for &(v, w) in &adj[u] {
                    if du + w < d[v] {
                        d[v] = du + w;
                        heap.push(Reverse((Ord64(d[v]), v)));
                    }
                }
            }
            d
        };
        if ns == 0 {
            return None;
        }
        let d0 = dist(0);
        if d0.iter().any(|x| !x.is_finite()) {
            return None; // not one connected stretch
        }
        let end = (0..nodes).max_by(|&a, &b| d0[a].total_cmp(&d0[b]))?;
        let c = dist(end);
        let len = c.iter().copied().fold(0.0, f64::max);
        if len <= STRETCH_CUT_M {
            return None;
        }
        // Junctions along the coordinate.
        let mut junctions: Vec<f64> = (ns..nodes).map(|n| c[n]).collect();
        for (i, m) in place.members.iter().enumerate() {
            let e = m.edge as usize;
            let ed = &g.edges[e];
            let l = cx.len(e);
            let (a, b) = (first[i], first[i + 1] - 1);
            if m.open[0] || (m.s0 <= 0.01 && self.deg[ed.from.0 as usize] >= 3) {
                junctions.push(c[a]);
            }
            if m.open[1] || (m.s1 >= l - 0.01 && self.deg[ed.to.0 as usize] >= 3) {
                junctions.push(c[b]);
            }
        }
        let k = (len / STRETCH_CUT_M).ceil() as usize;
        let piece = len / k as f64;
        let w = ((STRETCH_CUT_M - piece) / 2.0).max(0.0);
        let mut cuts: Vec<f64> = Vec::new();
        for i in 1..k {
            let ideal = i as f64 * piece;
            let mut best = (f64::MIN, f64::MAX, ideal);
            let mut u = ideal - w;
            while u <= ideal + w + 1e-9 {
                let clear = junctions
                    .iter()
                    .map(|j| (u - j).abs())
                    .fold(f64::INFINITY, f64::min);
                let off = (u - ideal).abs();
                if clear > best.0 + 1e-9 || ((clear - best.0).abs() <= 1e-9 && off < best.1) {
                    best = (clear, off, u);
                }
                u += STEP_M;
            }
            cuts.push(best.2);
        }
        let bucket = |x: f64| cuts.iter().filter(|&&u| u < x).count();
        // Split every member where its coordinate crosses a cut.
        let mut parts: Vec<(Vec<Member>, Vec<u32>)> = vec![(Vec::new(), Vec::new()); k];
        let mut apart = Vec::new();
        let mut cut_seen = vec![false; cuts.len()];
        for (i, m) in place.members.iter().enumerate() {
            let e = m.edge as usize;
            let l = cx.len(e);
            let (a, b) = (first[i], first[i + 1]);
            // (s, open) of the interval ends.
            let mut ends: Vec<(f64, bool)> = vec![(m.s0, m.open[0])];
            for j in a..b - 1 {
                for (ci, &u) in cuts.iter().enumerate() {
                    let (c0, c1) = (c[j] - u, c[j + 1] - u);
                    if (c0 < 0.0) != (c1 < 0.0) {
                        let t = c0 / (c0 - c1);
                        let s = samples[j].s + t * (samples[j + 1].s - samples[j].s);
                        ends.push((s, true));
                        if !cut_seen[ci] {
                            cut_seen[ci] = true;
                            apart.push(Apart {
                                a: m.edge,
                                b: None,
                                why: Why::Limit,
                                at: cx.pos(e, s),
                                dh: 0.0,
                            });
                        }
                    }
                }
            }
            ends.push((m.s1, m.open[1]));
            ends.sort_by(|x, y| x.0.total_cmp(&y.0));
            for w2 in ends.windows(2) {
                let (s0, s1) = (w2[0].0, w2[1].0);
                if s1 - s0 < 0.01 {
                    continue;
                }
                let mid = (s0 + s1) / 2.0;
                // The coordinate at the middle, between the samples.
                let j = (a..b).min_by(|&x, &y| {
                    (samples[x].s - mid)
                        .abs()
                        .total_cmp(&(samples[y].s - mid).abs())
                })?;
                parts[bucket(c[j])].0.push(Member {
                    edge: m.edge,
                    s0,
                    s1,
                    inner: m.inner && s0 <= 1.0 && s1 >= l - 1.0,
                    open: [w2[0].1, w2[1].1],
                });
            }
        }
        for (i, &si) in place.surfaces.iter().enumerate() {
            parts[bucket(c[ns + i])].1.push(si);
        }
        let places: Vec<Place> = parts
            .into_iter()
            .filter(|p| !p.0.is_empty())
            .map(|(m, s)| {
                let mut p = self.place_of(m, s, true);
                p.stretch_cut = true;
                p.oversize = p.extent_m > MAX_EXTENT_M || p.arms > MAX_ARMS;
                p
            })
            .collect();
        (places.len() >= 2).then_some((places, apart))
    }
}

/// An `f64` ordered for the heap (no NaN here).
#[derive(Clone, Copy, PartialEq)]
struct Ord64(f64);

impl Eq for Ord64 {}

impl PartialOrd for Ord64 {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}

impl Ord for Ord64 {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        self.0.total_cmp(&o.0)
    }
}
