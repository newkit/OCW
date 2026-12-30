//! The side of a bridge where another way runs beside its own (a footway
//! or cycleway on the same deck or on a bridge of its own that touches
//! it, twin carriageways): **one whole barrier in the free strip between
//! the two ways, or a clean end** (spec 4.8.6 *Rule: one barrier between
//! two ways on a bridge*, v-next).
//!
//! The railings' line lies on the deck's edge, [`KERB_M`] beside the
//! carriageway. A way nearer than about a metre takes in that line, and
//! the plain cut left what stuck out: a stub, a bare strip, two decks in
//! each other. So:
//!
//! - the barrier stands in the middle of the strip, [`STRIP_CLEAR_M`] or
//!   more off both carriageways: the bridge's own parapet where it fits
//!   (a strip of 0.65 m), else a railing (0.4 m), one kind along the whole
//!   side; where not even that fits, nothing stands there;
//! - of two bridges beside each other the bigger way's
//!   ([`Rank`](crate::junction::rank::Rank)) has the barrier, the smaller
//!   one none beside it, and the smaller one's deck ends where the bigger
//!   one's begins;
//! - no stubs ([`without_stubs`]): what a cut leaves of a side is drawn
//!   only if it is long enough to be a railing.

use std::collections::HashMap;

use super::{RAIL_BELOW_M, RAIL_CLEAR_M, Spaces, samples};
use crate::bridges::{
    Bridge, BridgeSides, BridgeStructure, DECK_TOP_BELOW_M, KERB_M, PARAPET_H_M, RAIL_H_M, Railing,
    StripBarrier, railing_half_and_inset,
};
use crate::graph::RoadGraph;

/// A barrier in a strip keeps at least this far from both carriageways (m).
pub const STRIP_CLEAR_M: f64 = 0.15;
/// What a cut leaves of a side is left out below this length (m) …
pub const STUB_M: f32 = 2.0;
/// … and below this one where it is less than half of the side.
pub const STUB_OF_LONG_M: f32 = 3.0;
/// A way counts as beside the deck up to this far from its carriageway (m;
/// twice the kerb: their decks touch) and a little more.
const BESIDE_M: f64 = 1.5;
/// Two ways turning less than this from each other run beside each other
/// (cosine of 30°).
const BESIDE_COS: f64 = 0.866;
/// The bigger way's barrier this near stands for the smaller one's (m).
const SHARED_M: f64 = 0.5;
/// … at most this much higher or lower (m).
const SHARED_UP_M: f64 = 0.6;
/// Decks this near in height are one surface: the smaller one ends at the
/// bigger one's edge (m).
const LEVEL_M: f64 = 0.25;
/// A barrier's line moves sideways at most this much per metre.
const LEAN: f32 = 0.1;

/// The way beside a deck at one place.
#[derive(Debug, Clone, Copy)]
pub(super) struct Beside {
    /// The free strip between the carriageways (m; negative: they overlap).
    pub strip: f64,
    pub edge: u32,
    /// Its height.
    y: f64,
}

/// One place along a side.
#[derive(Debug, Clone, Copy)]
pub(super) struct Place {
    s: f32,
    /// Another road takes in the railing's usual line.
    blocked: bool,
    beside: Option<Beside>,
    /// The barrier's line (m from the centre line outwards), and whether it
    /// may stand there.
    off: f32,
    free: bool,
}

/// A side as planned on its own.
#[derive(Debug, Clone)]
pub(super) struct Side {
    places: Vec<Place>,
    railing: Railing,
    /// The barrier leaves the usual line.
    strip: bool,
}

fn out_sign(side: usize) -> f32 {
    if side == 0 { -1.0 } else { 1.0 }
}

/// The usual line of a railing of kind `r` (m from the centre line).
fn usual(b: &Bridge, r: Railing) -> f32 {
    b.width_m / 2.0 + KERB_M - railing_half_and_inset(r).1
}

fn barrier_top(r: Railing) -> f64 {
    f64::from(match r {
        Railing::Parapet => PARAPET_H_M,
        Railing::Rail => RAIL_H_M,
    })
}

/// What a barrier of kind `r` standing `off` m from the centre line on
/// `side` meets at `along` metres.
pub(super) fn barrier_hit(
    spaces: &mut Spaces<'_>,
    b: &Bridge,
    r: Railing,
    [along, off]: [f32; 2],
    clear: f64,
    skip: &dyn Fn(u32) -> bool,
) -> Option<([f64; 3], crate::road_clear::SurfaceHit)> {
    let at = b.side_point(along, off).map(f64::from);
    let foot = at[1] - f64::from(DECK_TOP_BELOW_M);
    spaces
        .hit(
            [at[0], at[2]],
            f64::from(railing_half_and_inset(r).0) + clear,
            foot - RAIL_BELOW_M,
            foot + barrier_top(r),
            skip,
        )
        .map(|h| (at, h))
}

/// The way running beside the deck on `side` at `along` metres.
fn beside(
    spaces: &mut Spaces<'_>,
    g: &RoadGraph,
    b: &Bridge,
    side: usize,
    along: f32,
    skip: &dyn Fn(u32) -> bool,
) -> Option<Beside> {
    let sign = out_sign(side);
    let half = f64::from(b.width_m) / 2.0;
    let line = usual(b, b.railing);
    let p = b.side_point(along, sign * line).map(f64::from);
    let foot = p[1] - f64::from(DECK_TOP_BELOW_M);
    let reach = BESIDE_M - (f64::from(line) - half);
    let hit = spaces.hit(
        [p[0], p[2]],
        reach,
        foot - RAIL_BELOW_M,
        foot + barrier_top(b.railing),
        skip,
    )?;
    let edge = hit.edge?;
    let (c, d) = b.at(along);
    let out = [-f64::from(d[1] * sign), f64::from(d[0] * sign)];
    // On this side, not under or across the deck.
    let away = (hit.at[0] - f64::from(c[0])) * out[0] + (hit.at[1] - f64::from(c[2])) * out[1];
    if away <= half {
        return None;
    }
    let e = g.edges.get(edge as usize)?;
    let dist = |w: &[[f64; 2]]| {
        let (a, v) = (w[0], [w[1][0] - w[0][0], w[1][1] - w[0][1]]);
        let l2 = (v[0] * v[0] + v[1] * v[1]).max(1e-12);
        let t = (((hit.at[0] - a[0]) * v[0] + (hit.at[1] - a[1]) * v[1]) / l2).clamp(0.0, 1.0);
        crate::junction::len(hit.at[0] - a[0] - v[0] * t, hit.at[1] - a[1] - v[1] * t)
    };
    let w = (e.points.windows(2)).min_by(|a, b| dist(a).total_cmp(&dist(b)))?;
    let v = [w[1][0] - w[0][0], w[1][1] - w[0][1]];
    let cos = (v[0] * f64::from(d[0]) + v[1] * f64::from(d[1]))
        / crate::junction::len(v[0], v[1]).max(1e-9);
    // (Past its end it is no longer beside.)
    let to = [hit.at[0] - p[0], hit.at[1] - p[2]];
    let ahead = (to[0] * f64::from(d[0]) + to[1] * f64::from(d[1])).abs();
    let level = ahead <= 0.6 * crate::junction::len(to[0], to[1]) + 0.05;
    (cos.abs() >= BESIDE_COS && level).then_some(Beside {
        strip: f64::from(line) - half + hit.edge_m,
        edge,
        y: hit.y,
    })
}

/// Plans `side` of `b` on its own. `blocked(s)`: another road takes in the
/// usual line at `s`.
pub(super) fn plan(
    spaces: &mut Spaces<'_>,
    g: &RoadGraph,
    b: &Bridge,
    side: usize,
    skip: &dyn Fn(u32) -> bool,
    blocked: &mut dyn FnMut(&mut Spaces<'_>, f32) -> bool,
) -> Side {
    let line = usual(b, b.railing);
    let places: Vec<Place> = samples(b.length_m())
        .into_iter()
        .map(|s| {
            let blocked = blocked(spaces, s);
            Place {
                s,
                blocked,
                beside: beside(spaces, g, b, side, s, skip),
                off: line,
                free: !blocked,
            }
        })
        .collect();
    let on_the_edge = matches!(
        b.structure,
        BridgeStructure::Truss | BridgeStructure::Covered
    );
    let mut best = Side {
        places,
        railing: b.railing,
        strip: false,
    };
    if on_the_edge || !best.places.iter().any(|p| p.blocked && p.beside.is_some()) {
        return best;
    }
    let mut most = 0;
    let half = b.width_m / 2.0;
    let thin = (b.railing != Railing::Rail).then_some(Railing::Rail);
    for r in std::iter::once(b.railing).chain(thin) {
        let t = f64::from(railing_half_and_inset(r).0);
        let mut places = best.places.clone();
        for p in &mut places {
            // (In whole centimetres: nothing in a file hangs on the last
            // digit.)
            let middle = p.beside.map_or(f32::INFINITY, |w| {
                half + ((w.strip / 2.0).max(0.0) * 100.0).round() as f32 / 100.0
            });
            p.off = middle.min(usual(b, r));
        }
        // No sudden step where the other way begins or ends.
        for k in 1..places.len() {
            let to = places[k - 1].off + (places[k].s - places[k - 1].s) * LEAN;
            places[k].off = places[k].off.min(to);
        }
        for k in (1..places.len()).rev() {
            let to = places[k].off + (places[k].s - places[k - 1].s) * LEAN;
            places[k - 1].off = places[k - 1].off.min(to);
        }
        for p in &mut places {
            let own = f64::from(p.off - half) >= t + STRIP_CLEAR_M - 0.006;
            p.free = own && {
                let at = [p.s, out_sign(side) * p.off];
                barrier_hit(spaces, b, r, at, STRIP_CLEAR_M - 0.006, skip).is_none()
            };
        }
        let n = places.iter().filter(|p| p.free).count();
        // (The bridge's own kind unless it leaves a metre more open.)
        if n > most + 10 {
            most = n;
            best = Side {
                places,
                railing: r,
                strip: true,
            };
        }
    }
    best
}

/// Where the barriers of the bridges done so far stand, by the edge they
/// belong to.
pub(super) type Standing = HashMap<u32, Vec<[[f64; 3]; 2]>>;

/// The runs `[from, to]` of consecutive places `f` holds for.
fn runs(places: &[Place], f: impl Fn(&Place) -> bool) -> Vec<[f32; 2]> {
    let mut out: Vec<[f32; 2]> = Vec::new();
    let mut open = false;
    for p in places {
        if !f(p) {
            open = false;
        } else if open {
            out.last_mut().expect("open")[1] = p.s;
        } else {
            out.push([p.s, p.s]);
            open = true;
        }
    }
    out
}

/// `runs` of a side `len` metres long without the stubs: what a cut leaves
/// is kept from [`STUB_M`] on (from [`STUB_OF_LONG_M`] on where it is less
/// than half of the side), and a shorter piece only where the railing goes
/// on on the next deck (`joined`: at the start, at the end).
pub fn without_stubs(runs: Vec<[f32; 2]>, len: f32, joined: [bool; 2]) -> Vec<[f32; 2]> {
    runs.into_iter()
        .filter(|&[a, b]| {
            let l = b - a;
            let whole = l > len - 0.05;
            let goes_on = (joined[0] && a < 0.05) || (joined[1] && b > len - 0.05);
            whole
                || (goes_on && l >= super::MIN_RUN_M)
                || l >= STUB_OF_LONG_M
                || (l >= STUB_M && l >= len / 2.0)
        })
        .collect()
}

/// `pts` (along, value) without the points that lie on the line of the
/// others within `near`.
fn simplified(pts: &[[f32; 2]], near: f32) -> Vec<[f32; 2]> {
    let n = pts.len();
    if n < 3 {
        return pts.to_vec();
    }
    let (a, b) = (pts[0], pts[n - 1]);
    let off = |p: &[f32; 2]| {
        (p[1] - a[1] - (b[1] - a[1]) * (p[0] - a[0]) / (b[0] - a[0]).max(1e-6)).abs()
    };
    let k = (1..n - 1)
        .max_by(|&i, &j| off(&pts[i]).total_cmp(&off(&pts[j])))
        .expect("inner points");
    if off(&pts[k]) <= near {
        return vec![a, b];
    }
    let mut out = simplified(&pts[..=k], near);
    out.pop();
    out.extend(simplified(&pts[k..], near));
    out
}

/// What [`finish`] decided for a side.
#[derive(Debug, Clone, Default)]
pub(super) struct Done {
    /// The runs on the usual line; `None`: whole.
    pub runs: Option<Vec<[f32; 2]>>,
    pub barriers: Vec<StripBarrier>,
    pub reach: Vec<[f32; 2]>,
    /// Metres of railing standing, places left to the other way's barrier,
    /// stubs left out.
    pub kept_m: f32,
    pub shared: bool,
    pub stubs: usize,
}

/// The side with the bigger ways' barriers known (`walls(edge)`: those
/// standing on the road of `edge`). `bigger(edge)`: that way
/// outranks the bridge's own; `deck(edge, p)`: the height of its bridge's
/// deck at `p`, if one lies there.
pub(super) fn finish(
    b: &Bridge,
    side: usize,
    plan: &Side,
    joined: [bool; 2],
    walls: &dyn Fn(u32) -> Vec<[[f64; 3]; 2]>,
    bigger: &dyn Fn(u32) -> bool,
    deck: &dyn Fn(u32, [f64; 2]) -> Option<f64>,
) -> Done {
    let sign = out_sign(side);
    let len = b.length_m();
    let mut known: HashMap<u32, Vec<[[f64; 3]; 2]>> = HashMap::new();
    let shared: Vec<bool> = plan
        .places
        .iter()
        .map(|p| {
            let Some(w) = p.beside.filter(|w| bigger(w.edge)) else {
                return false;
            };
            let at = b.side_point(p.s, sign * p.off).map(f64::from);
            let l = known.entry(w.edge).or_insert_with(|| walls(w.edge));
            l.iter().any(|[a, c]| {
                let v = [c[0] - a[0], c[2] - a[2]];
                let l2 = (v[0] * v[0] + v[1] * v[1]).max(1e-12);
                let t = ((at[0] - a[0]) * v[0] + (at[2] - a[2]) * v[1]) / l2;
                let t = t.clamp(0.0, 1.0);
                let d = crate::junction::len(at[0] - a[0] - v[0] * t, at[2] - a[2] - v[1] * t);
                d <= SHARED_M && (a[1] + (c[1] - a[1]) * t - at[1]).abs() <= SHARED_UP_M
            })
        })
        .collect();
    let left = |p: &Place| shared[((p.s / super::STEP_M).round() as usize).min(shared.len() - 1)];
    let mut done = Done {
        shared: shared.contains(&true),
        ..Default::default()
    };
    // On the usual line: all an app without the strips draws.
    let usual = runs(&plan.places, |p| !p.blocked && !left(p));
    if usual != [[0.0, len]] {
        let n = usual.len();
        let kept = without_stubs(usual, len, joined);
        done.stubs = n - kept.len();
        done.runs = Some(kept);
    }
    if plan.strip {
        let all = runs(&plan.places, |p| p.free && !left(p));
        let n = all.len();
        let all = without_stubs(all, len, joined);
        done.stubs = n - all.len();
        for [from, to] in all {
            let line: Vec<[f32; 2]> = plan
                .places
                .iter()
                .filter(|p| p.s >= from && p.s <= to)
                .map(|p| [p.s, p.off])
                .collect();
            done.kept_m += to - from;
            done.barriers.push(StripBarrier {
                side: side as u8,
                railing: plan.railing,
                pts: simplified(&line, 0.02),
            });
        }
        if done.barriers.is_empty() {
            // Nothing fits: nothing stands, on the usual line neither.
            done.runs = Some(Vec::new());
        }
    } else {
        let runs = done.runs.iter().flatten();
        done.kept_m = done
            .runs
            .as_ref()
            .map_or(len, |_| runs.map(|r| r[1] - r[0]).sum());
    }
    // The smaller deck ends where the bigger one begins.
    if matches!(
        b.structure,
        BridgeStructure::Beam | BridgeStructure::Suspension
    ) && b.arches.is_empty()
    {
        let reach: Vec<[f32; 2]> = plan
            .places
            .iter()
            .map(|p| {
                let free = p.beside.filter(|w| bigger(w.edge)).and_then(|w| {
                    let half = f64::from(b.width_m) / 2.0;
                    let q = b.side_point(p.s, sign * (half + w.strip.max(0.0) / 2.0) as f32);
                    let y = deck(w.edge, [f64::from(q[0]), f64::from(q[2])])?;
                    let level = (y - f64::from(q[1])).abs() <= LEVEL_M
                        && (w.y - f64::from(q[1])).abs() <= LEVEL_M;
                    level.then_some((w.strip as f32 - KERB_M).clamp(0.0, KERB_M))
                });
                [p.s, free.unwrap_or(KERB_M)]
            })
            .collect();
        if reach.iter().any(|r| r[1] < KERB_M - 0.02) {
            done.reach = simplified(&reach, 0.02);
        }
    }
    done
}

/// Adds the barriers of `b` as they stand to `standing` (the bridge of edge
/// `edge`).
pub(super) fn stands(standing: &mut Standing, edge: u32, b: &Bridge) {
    let list = standing.entry(edge).or_default();
    for side in 0..2 {
        for r in b.barriers(side) {
            let line = b.barrier_line(&r);
            list.extend(
                line.windows(2)
                    .map(|w| [w[0], w[1]].map(|p| p.map(f64::from))),
            );
        }
    }
}

/// The sides' part of `BRSD`.
pub(super) fn sides_of([left, right]: [Done; 2]) -> BridgeSides {
    let mut barriers = left.barriers;
    barriers.extend(right.barriers);
    BridgeSides {
        barriers,
        reach: [left.reach, right.reach],
    }
}

const _: () = assert!(STRIP_CLEAR_M < RAIL_CLEAR_M);
