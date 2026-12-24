//! Roads whose own profiles contradict each other get their heights from
//! the ground (2026-12-23; spec 4.8.10 *No false steep streets*).
//!
//! A road's own profile is the elevation data smoothed along the road and
//! eased to what its class allows. Beside a main road's dip that easing can
//! leave a street metres off its ground, and its other carriageway, smoothed
//! on its own, metres off on the other side (Punta de la Carretera, Puerto
//! de la Cruz: 2.7 m above and 1.2 m below, side by side). Levelled with
//! each other, each half returned to its own height as fast as its class
//! allows: 28 % and 30 % over 5 m on a street that climbs 10 %. Two
//! profiles over [`LOOSE_STEP_M`] apart on level ground cannot both be
//! right, and one witness is left: the ground itself.
//!
//! So near such a level row ([`Level::over`]) the roads are given a new own
//! profile before the solve: the ground, smoothed over [`GROUND_M`], plus an
//! offset that brings it to the roads that keep their height (a main road's
//! height stays what the street below it has to reach), fading over
//! [`FADE_M`] along the roads **and across the level rows**: two halves of a
//! street get one height side by side, whichever of them the main road's
//! offset arrives on. Nothing in the solve changes, and no road's smoothing
//! elsewhere.

use super::{LOOSE_STEP_M, Level, P2};
use crate::profile::grade_limit;
use crate::surface_solve::{Samples, capped_class, class_weight, samples_of};
use ocw_world::graph::RoadGraph;
use std::collections::BTreeMap;

/// A road's own height counts no more within this of the level row (m along
/// the roads) …
pub const LOOSE_M: f64 = 40.0;
/// … and up to here as long as its profile stays over [`LOOSE_STEP_M`] off
/// the ground: an easing that is wrong at the junction is wrong until it is
/// back at its ground.
pub const LOOSE_FAR_M: f64 = 120.0;
/// The ground is smoothed over this length (m) along the roads.
pub const GROUND_M: f64 = 10.0;
/// The offset to the roads that keep their height fades over this length
/// (m): 2 m of it make a climb some 2.5 % steeper beside them, no more.
pub const FADE_M: f64 = 80.0;

/// The weight of a level row between two roads beside the offset's fading
/// (some ten times a profile step's).
const TIE: f64 = 1e4;

/// Nodes with their shares, and the sum they should have.
type Tie = (Vec<(usize, f64)>, f64);

/// Per edge the samples (first, last) whose own height no longer counts.
pub(crate) type Loose = BTreeMap<usize, Vec<(usize, usize)>>;

/// The stretches near the level rows over [`LOOSE_STEP_M`], along roads no
/// heavier than the row's own two; main roads and structures keep their
/// height.
pub(crate) fn stretches(
    g: &RoadGraph,
    rows: &[Level],
    ground: &impl Fn(P2) -> Option<f64>,
) -> Loose {
    let ne = g.edges.len();
    let adj = g.adjacency();
    let mut samples: BTreeMap<usize, Samples> = BTreeMap::new();
    let mut found: BTreeMap<usize, Vec<bool>> = BTreeMap::new();
    let keeps = |e: usize| {
        let edge = &g.edges[e];
        edge.bridge || edge.tunnel || capped_class(edge.class) || edge.profile.len() < 2
    };
    for l in rows.iter().filter(|l| l.over && l.a.0 < ne && l.b.0 < ne) {
        for (e0, s0) in [l.a, l.b] {
            if keeps(e0) {
                continue;
            }
            let most = class_weight(g.edges[e0].class);
            // From an arc of an edge, `d` m from the row, up or down it.
            let mut open = vec![(e0, s0, 0.0, false), (e0, s0, 0.0, true)];
            let mut walked: BTreeMap<u32, f64> = BTreeMap::new();
            while let Some((e, s, d, up)) = open.pop() {
                let edge = &g.edges[e];
                let sm = samples
                    .entry(e)
                    .or_insert_with(|| samples_of(&edge.points, edge.profile.len()));
                let n = sm.arcs.len();
                let marks = found.entry(e).or_insert_with(|| vec![false; n]);
                let ahead: Vec<usize> = if up {
                    (0..n).filter(|&i| sm.arcs[i] >= s - 1e-9).collect()
                } else {
                    (0..n).rev().filter(|&i| sm.arcs[i] <= s + 1e-9).collect()
                };
                let mut through = true;
                for i in ahead {
                    let at = d + (sm.arcs[i] - s).abs();
                    let off = || {
                        ground(sm.pos[i])
                            .is_some_and(|h| (edge.profile[i] - h).abs() > LOOSE_STEP_M)
                    };
                    let far = at <= LOOSE_FAR_M && grade_limit(edge.class).is_some();
                    if at > LOOSE_M && !(far && off()) {
                        through = false;
                        break;
                    }
                    marks[i] = true;
                }
                if !through {
                    continue;
                }
                let (v, d) = if up {
                    (edge.to, d + sm.len - s)
                } else {
                    (edge.from, d + s)
                };
                if walked.get(&v.0).is_some_and(|&x| x <= d) {
                    continue;
                }
                walked.insert(v.0, d);
                for &f in &adj[v.0 as usize] {
                    let next = &g.edges[f];
                    if f == e || keeps(f) || class_weight(next.class) > most {
                        continue;
                    }
                    if next.from == v {
                        open.push((f, 0.0, d, true));
                    }
                    if next.to == v {
                        let len = samples
                            .entry(f)
                            .or_insert_with(|| samples_of(&next.points, next.profile.len()))
                            .len;
                        open.push((f, len, d, false));
                    }
                }
            }
        }
    }
    let runs = |m: Vec<bool>| {
        let mut out: Vec<(usize, usize)> = Vec::new();
        for i in (0..m.len()).filter(|&i| m[i]) {
            match out.last_mut() {
                Some(x) if x.1 + 1 == i => x.1 = i,
                _ => out.push((i, i)),
            }
        }
        out
    };
    found
        .into_iter()
        .map(|(e, m)| (e, runs(m)))
        .filter(|(_, r)| !r.is_empty())
        .collect()
}

/// Gives `profiles` (one per edge of `g`, equal where roads meet) the
/// ground's heights on the `loose` stretches, equal at the level `rows`.
pub(crate) fn reground(
    g: &RoadGraph,
    profiles: &mut [Vec<f64>],
    loose: &Loose,
    rows: &[Level],
    ground: &impl Fn(P2) -> Option<f64>,
) {
    let is = |e: usize, i: usize| {
        loose
            .get(&e)
            .is_some_and(|r| r.iter().any(|&(a, b)| (a..=b).contains(&i)))
    };
    let adj = g.adjacency();
    // A vertex keeps its height where a road there does.
    let free_v = |v: u32| {
        adj[v as usize].iter().all(|&e| {
            let edge = &g.edges[e];
            (edge.from.0 != v || is(e, 0)) && (edge.to.0 != v || is(e, profiles[e].len() - 1))
        })
    };
    // The nodes: the loose samples and those they meet, a vertex once.
    #[derive(PartialEq, Eq, PartialOrd, Ord, Clone, Copy)]
    enum N {
        V(u32),
        S(usize, usize),
    }
    let name = |e: usize, i: usize| {
        if i == 0 {
            N::V(g.edges[e].from.0)
        } else if i + 1 == profiles[e].len() {
            N::V(g.edges[e].to.0)
        } else {
            N::S(e, i)
        }
    };
    let mut index: BTreeMap<N, usize> = BTreeMap::new();
    let (mut own, mut at, mut fixed) = (Vec::new(), Vec::new(), Vec::new());
    let mut links: Vec<(usize, usize, f64)> = Vec::new();
    for (&e, runs) in loose {
        let s = samples_of(&g.edges[e].points, profiles[e].len());
        let n = s.arcs.len();
        let mut last_done = 0;
        for &(a, b) in runs {
            let (a, b) = (a.saturating_sub(1), (b + 1).min(n - 1));
            let mut before = None;
            for (i, &h) in profiles[e].iter().enumerate().take(b + 1).skip(a) {
                let k = *index.entry(name(e, i)).or_insert_with(|| {
                    own.push(h);
                    at.push(ground(s.pos[i]).unwrap_or(h));
                    fixed.push(match name(e, i) {
                        N::V(v) => !free_v(v),
                        N::S(..) => !is(e, i),
                    });
                    own.len() - 1
                });
                // (Runs one sample apart share it, no interval twice.)
                if let Some(j) = before
                    && i > last_done
                {
                    links.push((j, k, (s.arcs[i] - s.arcs[i - 1]).max(0.05)));
                    last_done = i;
                }
                before = Some(k);
            }
        }
    }
    if own.is_empty() {
        return;
    }
    // The ground smoothed: (1 - L²·d²/ds²) h = ground, the ground itself
    // where a road ends or keeps its height. Then the offset of those that
    // keep it, fading along the others.
    let mut met = vec![0u32; own.len()];
    for &(a, b, _) in &links {
        met[a] += 1;
        met[b] += 1;
    }
    let ends: Vec<bool> = (0..own.len()).map(|k| fixed[k] || met[k] < 2).collect();
    let smooth = solve(&links, &ends, &[], &at, &at, GROUND_M);
    let off: Vec<f64> = own.iter().zip(&at).map(|(a, b)| a - b).collect();
    let mut ties: Vec<Tie> = Vec::new();
    for l in rows {
        if [l.a.0, l.b.0].iter().any(|&e| profiles[e].len() < 2)
            || !(loose.contains_key(&l.a.0) || loose.contains_key(&l.b.0))
        {
            continue;
        }
        // Height a - height b = 0, in the offsets of the nodes.
        let (mut shares, mut rest, mut free) = (Vec::new(), 0.0, false);
        for ((e, s), sign) in [(l.a, 1.0), (l.b, -1.0)] {
            let arcs = samples_of(&g.edges[e].points, profiles[e].len()).arcs;
            let j = arcs.partition_point(|&x| x < s).clamp(1, arcs.len() - 1);
            let t = ((s - arcs[j - 1]) / (arcs[j] - arcs[j - 1]).max(1e-9)).clamp(0.0, 1.0);
            for (i, w) in [(j - 1, sign * (1.0 - t)), (j, sign * t)] {
                match index.get(&name(e, i)) {
                    Some(&k) => {
                        shares.push((k, w));
                        rest += w * smooth[k];
                        free |= !fixed[k] && w != 0.0;
                    }
                    None => rest += w * profiles[e][i],
                }
            }
        }
        if free {
            ties.push((shares, -rest));
        }
    }
    let off = solve(&links, &fixed, &ties, &off, &vec![0.0; own.len()], FADE_M);
    for (&n, &k) in &index {
        if fixed[k] {
            continue;
        }
        let h = smooth[k] + off[k];
        match n {
            N::S(e, i) => profiles[e][i] = h,
            N::V(v) => {
                for &e in &adj[v as usize] {
                    let edge = &g.edges[e];
                    let p = &mut profiles[e];
                    if edge.from.0 == v {
                        p[0] = h;
                    }
                    if edge.to.0 == v
                        && let Some(x) = p.last_mut()
                    {
                        *x = h;
                    }
                }
            }
        }
    }
}

/// The heights with `sum len·(h - to)² + length²·(dh)²/len` least (and
/// [`TIE`] times the square of what the `ties` miss), the `fixed` ones held
/// at `held` (conjugate gradients, diagonally scaled; the
/// same result on every machine).
fn solve(
    links: &[(usize, usize, f64)],
    fixed: &[bool],
    ties: &[Tie],
    held: &[f64],
    to: &[f64],
    length: f64,
) -> Vec<f64> {
    let n = fixed.len();
    let mut mass = vec![1e-9; n];
    for &(a, b, l) in links {
        mass[a] += 0.5 * l;
        mass[b] += 0.5 * l;
    }
    let k2 = length * length;
    let apply = |x: &[f64]| {
        let mut y: Vec<f64> = x.iter().zip(&mass).map(|(x, m)| x * m).collect();
        for &(a, b, l) in links {
            let f = k2 * (x[a] - x[b]) / l;
            y[a] += f;
            y[b] -= f;
        }
        for (shares, _) in ties {
            let f = TIE * shares.iter().map(|&(k, w)| w * x[k]).sum::<f64>();
            for &(k, w) in shares {
                y[k] += w * f;
            }
        }
        y
    };
    let mut diag = mass.clone();
    for &(a, b, l) in links {
        diag[a] += k2 / l;
        diag[b] += k2 / l;
    }
    let mut want: Vec<f64> = (0..n).map(|i| mass[i] * to[i]).collect();
    for (shares, sum) in ties {
        for &(k, w) in shares {
            diag[k] += TIE * w * w;
            want[k] += TIE * w * sum;
        }
    }
    let mut x: Vec<f64> = (0..n)
        .map(|i| if fixed[i] { held[i] } else { to[i] })
        .collect();
    let free = |v: Vec<f64>| -> Vec<f64> {
        v.into_iter()
            .zip(fixed)
            .map(|(v, &f)| if f { 0.0 } else { v })
            .collect()
    };
    let dot = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f64>();
    let ax = apply(&x);
    let mut r = free((0..n).map(|i| want[i] - ax[i]).collect());
    let mut z: Vec<f64> = r.iter().zip(&diag).map(|(r, d)| r / d).collect();
    let mut p = z.clone();
    let mut rz = dot(&r, &z);
    for _ in 0..4 * n + 50 {
        // Every node within some 10 µm.
        if r.iter().zip(&diag).all(|(r, d)| (r / d).abs() < 1e-7) {
            break;
        }
        let q = free(apply(&p));
        let a = rz / dot(&p, &q);
        for i in 0..n {
            x[i] += a * p[i];
            r[i] -= a * q[i];
        }
        z = r.iter().zip(&diag).map(|(r, d)| r / d).collect();
        let next = dot(&r, &z);
        let b = next / rz;
        rz = next;
        for i in 0..n {
            p[i] = z[i] + b * p[i];
        }
    }
    x
}
