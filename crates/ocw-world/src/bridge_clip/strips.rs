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
//! - it stands along (nearly) the whole stretch the strip is too narrow for
//!   two ([`WHOLE`]), or not at all: lanes that come together, part and
//!   come together again get no piece of wall between them where the gap is
//!   wide enough for a moment ([`whole_or_none`], [`kept`]);
//! - of two bridges beside each other one has the barrier, the other none
//!   beside it: where they lie level the bigger way
//!   ([`Rank`](crate::junction::rank::Rank)), where one lies more than
//!   [`SHARED_UP_M`] higher somewhere the higher one – its barrier is high
//!   enough for both ways, the lower one's is not. The smaller one's deck
//!   ends where the bigger one's begins;
//! - no stubs ([`without_stubs`]): what a cut leaves of a side is drawn
//!   only if it is long enough to be a railing.

use std::collections::HashMap;

use super::{RAIL_BELOW_M, RAIL_CLEAR_M, Spaces, samples};
use crate::bridges::{
    Bridge, BridgeSides, BridgeStructure, DECK_TOP_BELOW_M, KERB_M, MITRE_MAX, PARAPET_H_M,
    RAIL_H_M, Railing, StripBarrier, railing_half_and_inset,
};
use crate::graph::RoadGraph;

/// A barrier in a strip keeps at least this far from both carriageways (m).
pub const STRIP_CLEAR_M: f64 = 0.15;
/// Round-off in a local f32 width at the limit (0.05 mm).
const ROUND_M: f64 = 0.00005;
/// What a surface on a deck leaves of a barrier in a strip is left out below
/// this length (m).
pub const STUB_M: f32 = 2.0;
/// What a cut leaves of a side is left out below this length where it is
/// less than half of the side (m; half of a short bridge's side is a
/// parapet, and the bridge must not lose it on one side only) …
pub const STUB_OF_LONG_M: f32 = 3.0;
/// … and below this one where it ends beside another way with nothing
/// between the two from there on (m): a wall standing free between lanes.
pub const LOOSE_M: f32 = 8.0;
/// A barrier in the strip stands along at least this share of the stretch
/// the strip is too narrow for each way's own, in one piece.
pub const WHOLE: f32 = 0.8;
/// … or this one, where it begins at the stretch's end or is
/// [`LOOSE_M`] long.
pub const MOST: f32 = 0.5;
/// Other roads' mouths shorter than this do not end such a stretch (m).
const MOUTH_M: f32 = 1.0;
/// A way counts as beside the deck up to this far from its carriageway (m;
/// twice the kerb: their decks touch) and a little more.
const BESIDE_M: f64 = 1.5;
/// Two ways turning less than this from each other run beside each other
/// (cosine of 30°).
const BESIDE_COS: f64 = 0.866;
/// The other way's barrier this near stands for this one's (m) …
const SHARED_M: f64 = 0.5;
/// … its foot at most this much lower (m) or [`RAIL_BELOW_M`] higher: the
/// top of a parapet is no railing for a way lying higher than this over it.
pub(super) const SHARED_UP_M: f64 = 0.6;
/// Decks this near in height are one surface: the smaller one ends at the
/// bigger one's edge (m).
const LEVEL_M: f64 = 0.25;
/// A barrier's line moves sideways at most this much per metre.
const LEAN: f32 = 0.1;
/// A chord may move the barrier this far where there is room on both sides.
const SIMPLIFY_M: f64 = 0.02;

/// The way beside a deck at one place.
#[derive(Debug, Clone, Copy)]
pub(super) struct Beside {
    /// The free strip between the carriageways (m; negative: they overlap).
    pub strip: f64,
    pub edge: u32,
    /// Its height, and how much higher than the deck it lies (m).
    y: f64,
    pub up: f64,
}

/// One place along a side.
#[derive(Debug, Clone, Copy)]
pub(super) struct Place {
    s: f32,
    /// Another road takes in the railing's usual line.
    blocked: bool,
    beside: Option<Beside>,
    /// A way runs along with the deck and lies on it (lanes that have come
    /// together): no strip, and no mouth either.
    merged: bool,
    /// The barrier's line (m from the centre line outwards), and whether it
    /// may stand there.
    off: f32,
    free: bool,
    /// The line can move sideways a little and still clear both ways.
    slack: bool,
}

impl Place {
    /// Another way runs along here, beside the deck or on it.
    fn along(&self) -> bool {
        self.beside.is_some() || self.merged
    }
}

/// A side as planned on its own.
#[derive(Debug, Clone)]
pub(super) struct Side {
    places: Vec<Place>,
    railing: Railing,
    /// The barrier leaves the usual line.
    strip: bool,
}

impl Side {
    /// The ways beside it, place by place.
    pub(super) fn ways(&self) -> impl Iterator<Item = &Beside> {
        self.places.iter().filter_map(|p| p.beside.as_ref())
    }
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

/// Position along the deck's outward normal, from its centre.
fn offset(c: [f32; 3], out: [f64; 2], p: [f64; 2]) -> f64 {
    (p[0] - f64::from(c[0])) * out[0] + (p[1] - f64::from(c[2])) * out[1]
}

/// The way running beside the deck on `side` at `along` metres, and whether
/// one runs along on the deck itself.
fn beside(
    spaces: &mut Spaces<'_>,
    g: &RoadGraph,
    b: &Bridge,
    side: usize,
    along: f32,
    skip: &dyn Fn(u32) -> bool,
) -> (Option<Beside>, bool) {
    let none = (None, false);
    let sign = out_sign(side);
    let half = f64::from(b.width_m) / 2.0;
    let line = usual(b, b.railing);
    let p = b.side_point(along, sign * line).map(f64::from);
    let foot = p[1] - f64::from(DECK_TOP_BELOW_M);
    let reach = BESIDE_M - (f64::from(line) - half);
    // (As far up as down: each of two ways sees the other. The ways alone:
    // where two lanes join, the junction's surface may lie nearer.)
    let top = barrier_top(b.railing).max(RAIL_BELOW_M);
    let heights = [foot - RAIL_BELOW_M, foot + top];
    let hit = spaces.way([p[0], p[2]], reach, heights, skip);
    let Some((hit, edge)) = hit.and_then(|h| Some((h, h.edge?))) else {
        return none;
    };
    let (c, d) = b.at(along);
    let out = [-f64::from(d[1] * sign), f64::from(d[0] * sign)];
    // On this side, not under or across the deck.
    let away = offset(c, out, hit.at);
    let merged = away <= half;
    let Some(e) = g.edges.get(edge as usize) else {
        return none;
    };
    let dist = |w: &[[f64; 2]]| {
        let (a, v) = (w[0], [w[1][0] - w[0][0], w[1][1] - w[0][1]]);
        let l2 = (v[0] * v[0] + v[1] * v[1]).max(1e-12);
        let t = (((hit.at[0] - a[0]) * v[0] + (hit.at[1] - a[1]) * v[1]) / l2).clamp(0.0, 1.0);
        crate::junction::len(hit.at[0] - a[0] - v[0] * t, hit.at[1] - a[1] - v[1] * t)
    };
    let Some(w) = (e.points.windows(2)).min_by(|a, b| dist(a).total_cmp(&dist(b))) else {
        return none;
    };
    let v = [w[1][0] - w[0][0], w[1][1] - w[0][1]];
    let cos = (v[0] * f64::from(d[0]) + v[1] * f64::from(d[1]))
        / crate::junction::len(v[0], v[1]).max(1e-9);
    if cos.abs() < BESIDE_COS || merged {
        return (None, merged && cos.abs() >= BESIDE_COS);
    }
    // (Past its end it is no longer beside.)
    let to = [hit.at[0] - p[0], hit.at[1] - p[2]];
    let ahead = (to[0] * f64::from(d[0]) + to[1] * f64::from(d[1])).abs();
    let level = ahead <= 0.6 * crate::junction::len(to[0], to[1]) + 0.05;
    let way = level.then_some(Beside {
        // The probe is stored in f32 world coordinates. Far from
        // the origin its actual position can differ from the requested
        // offset by millimetres. Measure from where the query ran.
        strip: offset(c, out, [p[0], p[2]]) - half + hit.edge_m,
        edge,
        y: hit.y,
        up: hit.y - p[1],
    });
    (way, false)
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
            let (beside, merged) = beside(spaces, g, b, side, s, skip);
            Place {
                s,
                blocked,
                beside,
                merged,
                off: line,
                free: !blocked,
                slack: false,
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
            // Round the whole strip to centimetres before halving it.
            // A 65 cm strip needs the parapet at exactly 32.5 cm.
            let middle = p.beside.map_or(f32::INFINITY, |w| {
                half + (w.strip.max(0.0) * 100.0).round() as f32 / 200.0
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
        // A chord across a taper can cut into the other way's
        // clearance. Check the room for it at each sample as well.
        for p in &mut places {
            let mut fits = |extra: f64| {
                let clear = STRIP_CLEAR_M + extra;
                let at = [p.s, out_sign(side) * p.off];
                f64::from(p.off - half) + ROUND_M >= t + clear
                    && p.beside
                        .is_none_or(|w| w.strip + ROUND_M >= 2.0 * (t + clear))
                    && barrier_hit(spaces, b, r, at, clear - ROUND_M, skip).is_none()
            };
            // At a bend a change of offset moves the vertex by up
            // to the mitre factor at the corner.
            p.slack = fits(SIMPLIFY_M * f64::from(MITRE_MAX));
            p.free = p.slack || fits(0.0);
        }
        whole_or_none(&mut places);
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

/// The strip's barrier along the whole of a stretch or not at all: a
/// stretch is where a way beside takes in the usual line. One piece must
/// cover [`WHOLE`] of it ([`MOST`] from one of its ends on: lanes that join
/// at last) – the others go –, else nothing stands in it.
fn whole_or_none(places: &mut [Place]) {
    let n = places.len();
    let mut k = 0;
    while k < n {
        if !(places[k].blocked && places[k].along()) {
            k += 1;
            continue;
        }
        // To the last place beside before a mouth or the usual line.
        let mut last = k;
        for (j, p) in places.iter().enumerate().skip(k) {
            if !p.blocked || p.s - places[last].s > MOUTH_M {
                break;
            }
            if p.along() {
                last = j;
            }
        }
        let part = &mut places[k..=last];
        let long = |r: &[f32; 2]| r[1] - r[0];
        let of = (part[part.len() - 1].s - part[0].s).max(super::STEP_M);
        let (from, to) = (part[0].s, part[part.len() - 1].s);
        let best = runs(part, |p| p.free)
            .into_iter()
            .max_by(|a, b| long(a).total_cmp(&long(b)))
            .filter(|r| {
                let at_an_end = r[0] < from + 0.05 || r[1] > to - 0.05;
                let share = if at_an_end || long(r) >= LOOSE_M {
                    MOST
                } else {
                    WHOLE
                };
                long(r) + super::STEP_M >= share * of
            });
        for p in part {
            p.free &= best.is_some_and(|[a, b]| (a..=b).contains(&p.s));
        }
        k = last + 1;
    }
}

/// Where the barriers of the bridges stand, by the edge they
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
/// is kept from half of the side or [`STUB_OF_LONG_M`] on, and a shorter
/// piece only where the railing goes on on the next deck (`joined`: at the
/// start, at the end).
pub fn without_stubs(runs: Vec<[f32; 2]>, len: f32, joined: [bool; 2]) -> Vec<[f32; 2]> {
    runs.into_iter()
        .filter(|&[a, b]| {
            let l = b - a;
            let whole = l > len - 0.05;
            let goes_on = (joined[0] && a < 0.05) || (joined[1] && b > len - 0.05);
            whole || (goes_on && l >= super::MIN_RUN_M) || l >= STUB_OF_LONG_M || half_of(l, len)
        })
        .collect()
}

/// Whether a piece `l` metres long is at least half of a side of `len`.
pub fn half_of(l: f32, len: f32) -> bool {
    l >= super::MIN_RUN_M && l >= len / 2.0 - 0.05
}

/// The final sample is exactly at the end, even when the last step
/// is shorter than half the usual spacing.
fn sample_index(places: &[Place], s: f32) -> usize {
    let last = places.len() - 1;
    if s >= places[last].s {
        last
    } else {
        ((s / super::STEP_M).round() as usize).min(last)
    }
}

/// `runs` of `places` without what is no whole barrier: the stubs, and the
/// pieces that end free beside another way ([`LOOSE_M`]; free at both ends
/// between two ways that stay beside each other: half of the side).
/// `on`: how far the railing goes on beyond the deck's start and end (m);
/// `left`: the other way's barrier stands there.
fn kept(
    places: &[Place],
    all: Vec<[f32; 2]>,
    on: [f32; 2],
    left: &dyn Fn(&Place) -> bool,
) -> Vec<[f32; 2]> {
    let len = places.last().map_or(0.0, |p| p.s);
    let place = |s: f32| sample_index(places, s);
    // Whether a piece ends at `s` (`dir`: ±1 beyond it) with another way
    // beside it and nothing there: on either side of the end, as what cuts
    // it may be the surface the two ways join on.
    let loose = |s: f32, dir: isize| {
        let steps = (MOUTH_M / super::STEP_M) as isize;
        let near = |k: isize| {
            let i = place(s) as isize + dir * k;
            places.get(usize::try_from(i).ok()?)
        };
        !near(1).is_some_and(left) && (-steps..=steps).filter_map(near).any(Place::along)
    };
    all.into_iter()
        .filter(|&[a, b]| {
            let own = b - a;
            if own > len - 0.05 || half_of(own, len) {
                return true;
            }
            let (first, last) = (a < 0.05, b > len - 0.05);
            let long = own + if first { on[0] } else { 0.0 } + if last { on[1] } else { 0.0 };
            let ends = [!first && loose(a, -1), !last && loose(b, 1)];
            let between = || places[place(a)..=place(b)].iter().all(Place::along);
            own >= super::MIN_RUN_M
                && match ends {
                    [false, false] => long >= STUB_OF_LONG_M,
                    [true, true] if between() => false,
                    _ => long >= LOOSE_M,
                }
        })
        .collect()
}

/// `pts` (along, value) without the points that lie on the line of the
/// others within the allowance at that point.
fn simplified(pts: &[[f32; 2]], near: impl Fn(f32) -> f32 + Copy) -> Vec<[f32; 2]> {
    let n = pts.len();
    if n < 3 {
        return pts.to_vec();
    }
    let (a, b) = (pts[0], pts[n - 1]);
    let off = |p: &[f32; 2]| {
        (p[1] - a[1] - (b[1] - a[1]) * (p[0] - a[0]) / (b[0] - a[0]).max(1e-6)).abs() - near(p[0])
    };
    let k = (1..n - 1)
        .max_by(|&i, &j| off(&pts[i]).total_cmp(&off(&pts[j])))
        .expect("inner points");
    if off(&pts[k]) <= 0.0 {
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

/// What [`finish`] asks about the bridges around.
pub(super) struct Around<'a> {
    /// The other way's barrier is the one that stands between the two.
    pub yields: &'a dyn Fn(u32) -> bool,
    /// The barriers standing on the road of an edge the bridge yields to.
    pub walls: &'a dyn Fn(u32) -> Vec<[[f64; 3]; 2]>,
    /// The way of an edge outranks the bridge's own: its deck is whole.
    pub bigger: &'a dyn Fn(u32) -> bool,
    /// The height of such an edge's deck at a place, if one lies there.
    pub deck: &'a dyn Fn(u32, [f64; 2]) -> Option<f64>,
}

/// The side with the barriers around it known. `on`: how far the railing
/// goes on beyond the deck's start and end (m).
pub(super) fn finish(
    b: &Bridge,
    side: usize,
    plan: &Side,
    on: [f32; 2],
    around: &Around<'_>,
) -> Done {
    let Around {
        yields,
        walls,
        bigger,
        deck,
    } = around;
    let sign = out_sign(side);
    let len = b.length_m();
    let mut known: HashMap<u32, Vec<[[f64; 3]; 2]>> = HashMap::new();
    let shared: Vec<bool> = plan
        .places
        .iter()
        .map(|p| {
            let Some(w) = p.beside.filter(|w| yields(w.edge)) else {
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
                let up = a[1] + (c[1] - a[1]) * t - at[1];
                d <= SHARED_M && (-SHARED_UP_M..=RAIL_BELOW_M).contains(&up)
            })
        })
        .collect();
    let left = |p: &Place| shared[sample_index(&plan.places, p.s)];
    let mut done = Done {
        shared: shared.contains(&true),
        ..Default::default()
    };
    // On the usual line: all an app without the strips draws.
    let usual = runs(&plan.places, |p| !p.blocked && !left(p));
    if usual != [[0.0, len]] {
        let n = usual.len();
        let left_of = kept(&plan.places, usual, on, &left);
        done.stubs = n - left_of.len();
        done.runs = Some(left_of);
    }
    if plan.strip {
        let all = runs(&plan.places, |p| p.free && !left(p));
        let n = all.len();
        let all = kept(&plan.places, all, on, &left);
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
                pts: simplified(&line, |s| {
                    if plan.places[sample_index(&plan.places, s)].slack {
                        SIMPLIFY_M as f32
                    } else {
                        1e-6
                    }
                }),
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
            done.reach = simplified(&reach, |_| 0.02);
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A side `len` metres long: `blocked` and `beside` by the metre.
    fn places(len: f32, blocked: &[[f32; 2]], beside: &[[f32; 2]]) -> Vec<Place> {
        let on = |l: &[[f32; 2]], s: f32| l.iter().any(|r| (r[0]..=r[1]).contains(&s));
        (samples(len).into_iter())
            .map(|s| Place {
                s,
                blocked: on(blocked, s),
                merged: false,
                beside: on(beside, s).then_some(Beside {
                    strip: 0.5,
                    edge: 1,
                    y: 0.0,
                    up: 0.0,
                }),
                off: 3.0,
                free: !on(blocked, s),
                slack: false,
            })
            .collect()
    }

    fn left(p: &[Place], on: [f32; 2]) -> Vec<[f32; 2]> {
        let whole = kept(p, runs(p, |p| p.free), on, &|_| false);
        whole
            .into_iter()
            .map(|r| r.map(|v| (v * 10.0).round() / 10.0))
            .collect()
    }

    /// What is free for a moment between two ways side by side is no
    /// barrier; what stands between two mouths or away from the other way is.
    #[test]
    fn a_piece_that_ends_free_beside_another_way_is_long_or_none() {
        let all = [[0.0, 60.0]];
        // Between lanes, free at both ends: half of the side or none.
        let p = |a: f32, b: f32| places(60.0, &[[0.0, a], [b, 60.0]], &all);
        assert!(left(&p(24.05, 30.35), [0.0; 2]).is_empty());
        assert!(left(&p(20.05, 45.35), [0.0; 2]).is_empty());
        assert_eq!(left(&p(10.05, 45.35), [0.0; 2]).len(), 1);
        // From the deck's end on: 8 m, the next deck's railing counted in.
        let p = |b: f32| places(60.0, &[[b, 60.0]], &all);
        assert!(left(&p(5.05), [0.0; 2]).is_empty());
        assert_eq!(left(&p(5.05), [4.0, 0.0]), [[0.0, 5.0]]);
        assert_eq!(left(&p(9.05), [0.0; 2]), [[0.0, 9.0]]);
        // Lanes that lie in each other up to where they part (Andorra,
        // 42.51402 N 1.55280 E: 6.3 of 45.4 m).
        let mut p = places(45.4, &[[0.0, 45.4]], &[[24.0, 30.3]]);
        for p in &mut p {
            p.merged = p.beside.is_none();
            p.free = p.beside.is_some();
        }
        assert!(left(&p, [0.0; 2]).is_empty());
        // (What cuts them there is the junction's surface.)
        let mut q = p.clone();
        for p in &mut q {
            p.merged = false;
        }
        assert!(left(&q, [0.0; 2]).is_empty());
        whole_or_none(&mut p);
        assert!(p.iter().all(|p| !p.free));
        // Between the mouths of two side roads.
        let p = places(60.0, &[[0.0, 20.0], [24.05, 60.0]], &[]);
        assert_eq!(left(&p, [0.0; 2]).len(), 1);
        // A short piece at the end only where a railing goes on there.
        let p = places(60.0, &[[1.05, 60.0]], &[]);
        assert!(left(&p, [0.0; 2]).is_empty());
        assert_eq!(left(&p, [5.0, 0.0]), [[0.0, 1.0]]);
        // Most of a short side stays.
        assert_eq!(left(&places(2.7, &[[1.85, 2.7]], &all), [0.0; 2]).len(), 1);
    }

    #[test]
    fn only_a_chord_that_leaves_room_at_every_sample_may_take_a_shortcut() {
        let line = [
            [0.0, 3.21],
            [0.25, 3.20],
            [0.50, 3.21],
            [0.75, 3.22],
            [1.0, 3.21],
        ];
        let simple = simplified(&line, |_| 0.02);
        assert_eq!(simple, [line[0], line[4]]);
        let tight = simplified(&line, |s| if s == 0.25 { 1e-6 } else { 0.02 });
        assert_eq!(tight, [line[0], line[1], line[4]]);
    }

    #[test]
    fn the_last_centimetre_has_its_own_sample() {
        for len in [108.8, 108.81, 108.89] {
            let p = places(len, &[], &[]);
            for (i, q) in p.iter().enumerate() {
                assert_eq!(sample_index(&p, q.s), i);
            }
        }
    }

    /// Three pieces with gaps between them are no whole barrier (Andorra,
    /// way 173168835: gaps of 4.3 and 1.0 m, 12.7 m above the ground).
    #[test]
    fn a_strip_has_its_barrier_in_one_piece_or_none() {
        let strip = |len: f32, free: &[[f32; 2]]| {
            let mut p = places(len, &[[0.0, len]], &[[0.0, len]]);
            for p in &mut p {
                p.free = free.iter().any(|r| (r[0]..=r[1]).contains(&p.s));
            }
            whole_or_none(&mut p);
            runs(&p, |p| p.free).len()
        };
        assert_eq!(strip(30.0, &[[0.0, 10.0], [14.3, 22.0], [23.0, 30.0]]), 0);
        assert_eq!(strip(30.0, &[[24.0, 30.0]]), 0);
        // Between the squares at both ends of a bridge (way 547248607).
        assert_eq!(strip(26.0, &[[4.0, 22.0]]), 1);
        assert_eq!(strip(12.0, &[[3.0, 10.0]]), 0);
        assert_eq!(strip(30.0, &[[0.0, 26.0], [28.0, 30.0]]), 1);
        assert_eq!(strip(30.0, &[[0.0, 30.0]]), 1);
    }
}
