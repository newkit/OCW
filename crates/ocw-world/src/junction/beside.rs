//! Roads side by side (spec 4.8.10 part 6, R3 / R11, W2c (2)): where two
//! roads on the ground run side by side at one height – one-way
//! carriageways, a slip road beside its road up to where they part, the
//! arms of a fork without a junction surface – and their carriageways
//! touch, lie on each other or leave a gap narrower than [`GAP_M`], the
//! two edges are snapped to **one shared line**: the edge of the higher
//! road (by class, then the lower edge index – as [`super::JunctionSet::
//! over_roads`]) stays, the lower road's edge moves onto it (narrowing it
//! where they overlap, widening it across the gap) and takes the higher
//! road's height there. The two strips then make one surface, drawn once,
//! with no ground between them; the higher road is never changed, so the
//! rule is the same from both sides and needs no order.
//!
//! Roads that **only touch** (not connected in OSM, [`super::touching`])
//! are snapped only across a gap up to [`super::touching::LOOSE_GAP_M`],
//! and never a path with a road or two carriageways of one road.
//!
//! Roads beside each other at different heights (more than [`DH_M`]:
//! terraces, a ramp beside its road, Q9's kind (ii)) are not paved
//! together – a bank or wall stands between them (W4b). Bridges, tunnels
//! and the paths drawn as a band of a road's side (J7) take no part.
//!
//! Found from the road graph alone (pure, deterministic, wasm-safe), so
//! every tile, both apps and the analysis draw the same; the ridden
//! height is the road's own (a rider's line lies inside the carriageway).

use super::{P2, add, cumulative, dot, frame_at, height, len32, mul, norm, side_pos, sub};
use crate::graph::RoadGraph;

/// Gaps narrower than this between two carriageways are closed (m; R11).
pub const GAP_M: f64 = 1.0;
/// Only roads within this height of each other there are joined (m).
pub const DH_M: f64 = 0.15;
/// Only roads running within this angle of each other (degrees).
pub const PARALLEL_DEG: f64 = 30.0;
/// A road keeps at least this width when its edge moves onto another's
/// (m): where it lies on the other road more deeply it is left as it is
/// (the arms of a fork right at its vertex).
pub const MIN_WIDTH_M: f64 = 1.0;
/// The partners are looked for every this many metres along an edge.
pub const SAMPLE_M: f64 = 1.0;
/// The rows of a strip with a partner lie at most this far apart (m).
pub const ROW_M: f32 = 1.0;
/// How far round an edge point other roads are looked for (m).
const REACH_M: f64 = 15.0;

/// Per edge: for each sample along it (every [`SAMPLE_M`] from its `from`
/// end) and each side [left, right] the higher road its edge snaps to.
#[derive(Debug, Clone, PartialEq)]
pub struct Partners {
    pub step: f64,
    pub side: [Vec<Option<u32>>; 2],
    /// The partners that only touch this edge (not connected in OSM).
    pub loose: Vec<u32>,
}

impl Partners {
    /// The widest gap closed to partner `f` (m).
    pub fn max_gap(&self, f: usize) -> f64 {
        max_gap(self.loose.contains(&(f as u32)))
    }

    /// The partner of side `k` nearest to `s` (m from the edge's `from`
    /// end).
    pub fn at(&self, k: usize, s: f64) -> Option<usize> {
        let v = &self.side[k];
        if v.is_empty() {
            return None;
        }
        let i = (s / self.step).round().clamp(0.0, (v.len() - 1) as f64) as usize;
        v[i].map(|f| f as usize)
    }

    /// Whether either side has a partner within `s0` – `s1`.
    pub fn any_within(&self, s0: f64, s1: f64) -> bool {
        let (a, b) = (s0.min(s1), s0.max(s1));
        let n = self.side[0].len();
        if n == 0 {
            return false;
        }
        let i0 = ((a / self.step).floor().max(0.0) as usize).min(n - 1);
        let i1 = ((b / self.step).ceil().max(0.0) as usize).min(n - 1);
        (i0..=i1).any(|i| self.side[0][i].is_some() || self.side[1][i].is_some())
    }
}

/// The widest gap closed between two carriageways (m): connected roads
/// under [`GAP_M`] (R11), roads that only touch up to
/// [`super::touching::LOOSE_GAP_M`].
fn max_gap(loose: bool) -> f64 {
    if loose {
        super::touching::LOOSE_GAP_M
    } else {
        GAP_M
    }
}

/// Whether edge `f` ranks above edge `e` (it keeps its edge).
pub fn higher(g: &RoadGraph, f: usize, e: usize) -> bool {
    let (a, b) = (&g.edges[f], &g.edges[e]);
    a.class < b.class || (a.class == b.class && f < e)
}

/// Whether edge `e` may take part (on the ground, a profile, not a path
/// drawn as a road's side band).
fn usable(g: &RoadGraph, side: &[bool], e: usize) -> bool {
    let x = &g.edges[e];
    !x.bridge
        && !x.tunnel
        && x.from != x.to
        && x.points.len() >= 2
        && !x.profile.is_empty()
        && !side.get(e).copied().unwrap_or(false)
}

/// The point of edge `f`'s centre line nearest to `p`: (point, distance
/// along `f`, its direction there), `None` where `p` lies past one of
/// `f`'s ends (another road goes on there).
fn nearest(g: &RoadGraph, f: usize, cum: &[f64], p: P2) -> Option<(P2, f64, P2)> {
    let e = &g.edges[f];
    let n = e.points.len();
    let mut best: Option<(f64, P2, f64, P2)> = None;
    for (k, w) in e.points.windows(2).enumerate() {
        let ab = sub(w[1], w[0]);
        let l2 = dot(ab, ab);
        if l2 <= 1e-12 {
            continue;
        }
        let l = l2.sqrt();
        let raw = dot(sub(p, w[0]), ab) / l2;
        if (k == 0 && raw * l < -0.05) || (k + 2 == n && (raw - 1.0) * l > 0.05) {
            continue;
        }
        let t = raw.clamp(0.0, 1.0);
        let q = add(w[0], mul(ab, t));
        let d = norm(sub(q, p));
        if best.is_none_or(|b| d < b.0) {
            best = Some((d, q, cum[k] + t * l, mul(ab, 1.0 / l)));
        }
    }
    best.map(|b| (b.1, b.2, b.3))
}

/// How far the edge point `at` of a road (its centre `c`, outward
/// direction `out`, height `h`, half width `half`) moves outward to lie on
/// edge `f`'s near edge line (negative: inward), and `f`'s height there;
/// `None` where `f` does not run beside it on that side at one height
/// within reach (module docs); a gap wider than `max` ([`Partners::
/// max_gap`]) is left.
#[allow(clippy::too_many_arguments)]
pub fn snap(
    g: &RoadGraph,
    f: usize,
    cum_f: &[f64],
    c: P2,
    out: P2,
    half: f64,
    h: f64,
    dir: P2,
    max: f64,
) -> Option<(f64, f64)> {
    let at = add(c, mul(out, half));
    let (q, s_f, d_f) = nearest(g, f, cum_f, at)?;
    if dot(dir, d_f).abs() < PARALLEL_DEG.to_radians().cos() {
        return None;
    }
    // Lateral offset of f's centre line from c, along `out`.
    let lat = dot(sub(q, c), out);
    if lat <= 0.0 {
        return None;
    }
    let ef = &g.edges[f];
    let hf = height(ef, s_f);
    if (hf - h).abs() > DH_M {
        return None;
    }
    let gap = lat - half - 0.5 * ef.width_m;
    let wide = if max < GAP_M {
        gap > max + 1e-9
    } else {
        gap >= max
    };
    if wide || 2.0 * half + gap < MIN_WIDTH_M {
        return None;
    }
    Some((gap, hf))
}

/// A road this far above or below a side is not under it (m): the
/// sidewalk of a road passes over or under it.
pub const SIDE_DH_M: f64 = 1.0;

/// Whether `p` at height `y` lies on edge `f`'s carriageway.
pub fn covers(g: &RoadGraph, f: usize, p: P2, y: f64) -> bool {
    let e = &g.edges[f];
    if e.points.len() < 2 || e.profile.is_empty() {
        return false;
    }
    nearest(g, f, &cumulative(&e.points), p).is_some_and(|(q, s, _)| {
        norm(sub(q, p)) < 0.5 * e.width_m - 0.05 && (height(e, s) - y).abs() <= SIDE_DH_M
    })
}

/// The partners of edge `ei` ([`Partners`]); `None` where it has none.
/// `degree`: the number of edges at each vertex – an edge that goes on
/// from `ei` at a way split (two edges there) is the same road, never its
/// partner. `connected(f)`: whether `f` is connected to `ei` in OSM
/// ([`super::JunctionSet::connected`]).
pub fn partners(
    g: &RoadGraph,
    grid: &super::plan::EdgeGrid,
    side: &[bool],
    degree: &[usize],
    ei: usize,
    connected: impl Fn(usize) -> bool,
) -> Option<Partners> {
    if !usable(g, side, ei) {
        return None;
    }
    let e = &g.edges[ei];
    let cum = cumulative(&e.points);
    let len = cum.last().copied().unwrap_or(0.0);
    let n = (len / SAMPLE_M).ceil().max(1.0) as usize;
    let half = 0.5 * e.width_m;
    let mut out: [Vec<Option<u32>>; 2] = [vec![None; n + 1], vec![None; n + 1]];
    // The candidates once per edge: higher roads on the ground near it
    // (not the same road going on at a way split), with their boxes.
    let (mut lo, mut hi) = (e.points[0], e.points[0]);
    for q in &e.points {
        lo = [lo[0].min(q[0]), lo[1].min(q[1])];
        hi = [hi[0].max(q[0]), hi[1].max(q[1])];
    }
    let r = half + GAP_M + 1.0;
    let cands: Vec<(usize, Vec<f64>, P2, P2)> = grid
        .near(
            [lo[0] - REACH_M, lo[1] - REACH_M],
            [hi[0] + REACH_M, hi[1] + REACH_M],
        )
        .into_iter()
        .filter(|&f| {
            if f == ei || !higher(g, f, ei) || !usable(g, side, f) {
                return false;
            }
            let ef = &g.edges[f];
            ![e.from, e.to].into_iter().any(|v| {
                (v == ef.from || v == ef.to) && degree.get(v.0 as usize).copied().unwrap_or(0) <= 2
            })
        })
        .map(|f| {
            let ef = &g.edges[f];
            let (mut a, mut b) = (ef.points[0], ef.points[0]);
            for q in &ef.points {
                a = [a[0].min(q[0]), a[1].min(q[1])];
                b = [b[0].max(q[0]), b[1].max(q[1])];
            }
            let m = 0.5 * ef.width_m + r;
            (
                f,
                cumulative(&ef.points),
                [a[0] - m, a[1] - m],
                [b[0] + m, b[1] + m],
            )
        })
        .collect();
    // The candidates that only touch: none of a kind that never merges.
    let mut loose = Vec::new();
    let cands: Vec<_> = cands
        .into_iter()
        .filter(|c| {
            if connected(c.0) {
                return true;
            }
            let may = super::touching::kinds_apart(e, &g.edges[c.0]).is_none();
            if may {
                loose.push(c.0 as u32);
            }
            may
        })
        .collect();
    if cands.is_empty() {
        return None;
    }
    let mut any = false;
    for i in 0..=n {
        let s = (i as f64 * SAMPLE_M).min(len);
        let (c, d) = frame_at(&e.points, &cum, s);
        let h = height(e, s);
        for (k, slot) in out.iter_mut().enumerate() {
            let o = if k == 1 {
                side_pos(d)
            } else {
                mul(side_pos(d), -1.0)
            };
            let at = add(c, mul(o, half));
            let mut best: Option<(f64, usize)> = None;
            for (f, cf, a, b) in &cands {
                if at[0] < a[0] || at[1] < a[1] || at[0] > b[0] || at[1] > b[1] {
                    continue;
                }
                let max = max_gap(loose.contains(&(*f as u32)));
                if let Some((gap, _)) = snap(g, *f, cf, c, o, half, h, d, max)
                    && best.is_none_or(|b| gap < b.0)
                {
                    best = Some((gap, *f));
                }
            }
            if let Some((_, f)) = best {
                slot[i] = Some(f as u32);
                any = true;
            }
        }
    }
    any.then_some(Partners {
        step: SAMPLE_M,
        side: out,
        loose,
    })
}

/// Snaps the rows of a strip of an edge (`pts` its centre points, `s`
/// their distances along the edge, `rows` their carriageway edges [left,
/// right], `keep` rows not to move – a junction surface's mouth row) onto
/// its partners' edge lines, the rows densified to [`ROW_M`] where it has
/// partners. Returns the new points, distances and rows.
#[allow(clippy::type_complexity)]
pub fn apply(
    g: &RoadGraph,
    p: &Partners,
    pts: &[[f32; 3]],
    s: &[f64],
    rows: &[[[f32; 3]; 2]],
    keep: &[bool],
) -> (Vec<[f32; 3]>, Vec<[[f32; 3]; 2]>, Vec<bool>, Vec<f64>) {
    let n = pts.len();
    let lerp = |x: [f32; 3], y: [f32; 3], t: f32| -> [f32; 3] {
        std::array::from_fn(|q| x[q] + (y[q] - x[q]) * t)
    };
    // Densify where there are partners.
    let (mut np, mut nr, mut nk, mut ns) = (
        Vec::with_capacity(n),
        Vec::with_capacity(n),
        Vec::with_capacity(n),
        Vec::with_capacity(n),
    );
    for i in 0..n {
        if i > 0 && p.any_within(s[i - 1], s[i]) {
            let (a, b) = (pts[i - 1], pts[i]);
            let l = len32(b[0] - a[0], b[2] - a[2]);
            let k = (l / ROW_M).ceil() as usize;
            for j in 1..k {
                let t = j as f32 / k as f32;
                np.push(lerp(a, b, t));
                nr.push([
                    lerp(rows[i - 1][0], rows[i][0], t),
                    lerp(rows[i - 1][1], rows[i][1], t),
                ]);
                nk.push(false);
                ns.push(s[i - 1] + (s[i] - s[i - 1]) * f64::from(t));
            }
        }
        np.push(pts[i]);
        nr.push(rows[i]);
        nk.push(keep[i]);
        ns.push(s[i]);
    }
    let cum_cache: std::collections::HashMap<usize, Vec<f64>> = p
        .side
        .iter()
        .flatten()
        .flatten()
        .map(|&f| (f as usize, cumulative(&g.edges[f as usize].points)))
        .collect();
    let m = np.len();
    for i in 0..m {
        if nk[i] {
            continue;
        }
        let r = nr[i];
        let c = [
            0.5 * f64::from(r[0][0] + r[1][0]),
            0.5 * f64::from(r[0][2] + r[1][2]),
        ];
        let across = [f64::from(r[1][0] - r[0][0]), f64::from(r[1][2] - r[0][2])];
        let width = norm(across);
        if width < 1e-6 {
            continue;
        }
        let right = mul(across, 1.0 / width);
        // The strip's direction there: square to its row.
        let mut dir = [right[1], -right[0]];
        let (a, b) = (np[i.saturating_sub(1)], np[(i + 1).min(m - 1)]);
        let fwd = [f64::from(b[0] - a[0]), f64::from(b[2] - a[2])];
        if dot(fwd, dir) < 0.0 {
            dir = mul(dir, -1.0);
        }
        let half = 0.5 * width;
        let mut moved = r;
        for k in 0..2 {
            let Some(f) = p.at(k, ns[i]) else { continue };
            let out = if k == 1 { right } else { mul(right, -1.0) };
            let h = f64::from(r[k][1]);
            if let Some((gap, hf)) = snap(g, f, &cum_cache[&f], c, out, half, h, dir, p.max_gap(f))
            {
                let q = add(c, mul(out, half + gap));
                // The corner keeps its own height: the two roads are
                // within DH_M of each other there (a seam of a few
                // centimetres at most; the joint height solve makes them
                // one, W3).
                let _ = hf;
                moved[k] = [q[0] as f32, r[k][1], q[1] as f32];
            }
        }
        // Never folded over: a row keeps its left and right.
        let w = [moved[1][0] - moved[0][0], moved[1][2] - moved[0][2]];
        if f64::from(w[0]) * right[0] + f64::from(w[1]) * right[1] >= MIN_WIDTH_M * 0.5 {
            nr[i] = moved;
        }
    }
    (np, nr, nk, ns)
}
