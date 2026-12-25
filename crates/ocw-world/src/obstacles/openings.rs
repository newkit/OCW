//! No fence in a fence (decision 2026-12-24, spec 14 Phase 12, 12B): no
//! barrier stands in or on another one, in any world.
//!
//! OSM maps a gate as a node of the fence it opens, a gate twice (as a
//! node and as a way), a wall and a hedge on the same nodes. Section `OBST`
//! of the packages built before this rule holds them all as mapped: the
//! fence runs on through the gate, which stands at its road's angle.
//! [`resolved_tile`] is what every reader takes instead of a tile's stored
//! obstacles – the renderer of both apps, the collisions of the server, the
//! prediction and the bots ([`super::WorldObstacles`]) –, so the drawn and
//! the solid shapes are the same; the world builder stores its result
//! ([`open_barriers`]). Pure, deterministic and idempotent: a package
//! stored that way comes out unchanged.
//!
//! - **A gate opens its line.** A gate, lift gate, cycle barrier or stile
//!   on a barrier line (or within half its width of one; bollards, blocks
//!   and other point barriers only on it) cuts the line by its width. It
//!   takes the line's direction: the straight chord between the two cut
//!   ends, also at a bend, where the opening is widened until the chord is
//!   the gate's width. At a line's end it reaches from the end over the
//!   mapped point, up to the next barrier. The line is open whether or not
//!   the gate is drawn (a road barrier is hidden by default, never solid).
//! - **One gate.** A gate way with a gate node on it is that gate, as wide
//!   as the way. Two gates in one opening share it, or the lesser one goes.
//! - **Two lines lying on each other** (within [`ON_LINE_M`], nearly
//!   parallel, for at least [`OVERLAP_MIN_M`]) are one: the gate way stays,
//!   else the wall, the hedge, the guard rail, the fence, else the longer
//!   line; the other is cut there (also a way that turns back on itself). Lines that meet, touch or cross stay.
//!
//! A line is stored whole in the tile of its first point, so a gate and its
//! line can lie in different tiles. A tile is resolved with the 8 tiles
//! round it, each item only against those stored in its own or a
//! neighbouring tile: the same result for a package, a streamed tile with
//! its ring and a piece of a build. A line that reaches two tiles away
//! is split at the tile borders by the builder first ([`split_far_lines`]).

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::{
    LineObstacle, ON_ROAD, ObstacleKind, Obstacles, PointObstacle, TileObstacles, segment_distance,
};
use crate::package::TileKey;

/// Flag: a gate that was looked at: set in its line – the line is cut, the
/// gate's width and angle are the opening's – or in none, as mapped (written
/// by [`open_barriers`]; older readers ignore it).
pub const IN_LINE: u8 = 8;

/// A point stands on a line, and two lines lie on each other, within this
/// (m).
pub const ON_LINE_M: f64 = 0.3;
/// Two lines lie on each other from this length on (m).
pub const OVERLAP_MIN_M: f64 = 0.5;
/// Pieces of a cut line shorter than this are left out (m; as the builder's
/// cuts at the roads).
pub const PIECE_MIN_M: f64 = 0.3;
/// The span of a gate or lift gate without a stored width (m; its model
/// file's).
pub const GATE_SPAN_M: f64 = 3.0;
/// The width of the staggered cycle barrier's model (m), which does not
/// stretch.
pub const CYCLE_SPAN_M: f64 = 2.1;
/// The opening round a bollard, block or other point barrier in a line (m).
pub const POST_OPENING_M: f64 = 1.5;
/// The narrowest gate (m).
pub const GATE_MIN_M: f64 = 0.8;
/// A gate its neighbours leave less than this goes.
const GATE_SLIT_M: f64 = 0.6;
/// A gate way up to this long is one gate with the node on it (m); a longer
/// one is a line with a gate in it.
pub const GATE_WAY_MAX_M: f64 = 12.0;
/// At a bend the opening's radius grows up to this many times half the
/// gate's width.
const BEND_GROW: f64 = 1.6;
/// Lines lie on each other up to this angle (the sine; 10°).
const ALONG_SIN: f64 = 0.174;
/// A barrier within this of the closed gate stands in it (m) …
const GATE_LAT_M: f64 = 0.1;
/// … but the line's ends at its posts do not (m; more than the rounding of
/// the stored width and angle).
const GATE_END_M: f64 = 0.1;
/// Two line ends within this are joined (m).
const JOINED_M: f64 = 0.05;
/// How far a gate on a road looks beyond its edge for the line's ends (m).
const ROAD_ENDS_M: f64 = 1.0;
/// Nothing about a gate reaches farther than this from it (m).
const REACH_M: f64 = 15.0;
const CELL_M: f64 = 16.0;

type P = [f64; 2];

fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1]]
}
fn dot(a: P, b: P) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}
fn cross(a: P, b: P) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}
fn len(a: P) -> f64 {
    dot(a, a).sqrt()
}
fn dist(a: P, b: P) -> f64 {
    len(sub(a, b))
}
fn lerp(a: P, b: P, t: f64) -> P {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}
fn unit(a: P) -> Option<P> {
    let l = len(a);
    (l > 1e-9).then(|| [a[0] / l, a[1] / l])
}
fn wide(p: [f32; 2]) -> P {
    [f64::from(p[0]), f64::from(p[1])]
}

/// Which of two lines lying on each other stays (the higher), `None` for a
/// line that is no barrier (a kerb).
pub fn line_rank(k: ObstacleKind) -> Option<u8> {
    Some(match k {
        ObstacleKind::GateLine => 5,
        ObstacleKind::Wall => 4,
        ObstacleKind::Hedge => 3,
        ObstacleKind::GuardRail => 2,
        ObstacleKind::Fence => 1,
        _ => return None,
    })
}

/// How a point barrier opens a line: its width (m) and whether its model
/// stretches; `None` for points that open none (posts, pylons, lamps,
/// trees, signs).
fn opening(p: &PointObstacle) -> Option<(f64, bool)> {
    let stored = f64::from(p.width_m);
    Some(match p.kind {
        ObstacleKind::Gate | ObstacleKind::LiftGate => {
            (if stored > 0.5 { stored } else { GATE_SPAN_M }, true)
        }
        ObstacleKind::CycleBarrier => (CYCLE_SPAN_M, false),
        ObstacleKind::Bollard | ObstacleKind::Block | ObstacleKind::Barrier => {
            (POST_OPENING_M, false)
        }
        _ => return None,
    })
}

/// Whether the point is a gate with a direction (its bars span a line).
fn is_gate(k: ObstacleKind) -> bool {
    matches!(
        k,
        ObstacleKind::Gate | ObstacleKind::LiftGate | ObstacleKind::CycleBarrier
    )
}

/// The closed gate's feet: across its way's direction, as drawn.
pub fn gate_feet(p: &PointObstacle) -> Option<[P; 2]> {
    if !is_gate(p.kind) {
        return None;
    }
    let w = match f64::from(p.width_m) {
        w if w > 0.5 => w,
        _ => opening(p)?.0,
    };
    let (s, c) = f64::from(p.angle).sin_cos();
    let at = wide(p.pos);
    let d = [-s * w / 2.0, c * w / 2.0];
    Some([sub(at, d), [at[0] + d[0], at[1] + d[1]]])
}

/// The part (t0, t1) of `a` → `b` whose points lie within `lat` of the line
/// through `p` → `q`, beside its part from `trim` after `p` to `trim`
/// before `q`.
fn band(a: P, b: P, p: P, q: P, lat: f64, trim: f64) -> Option<(f64, f64)> {
    let d = unit(sub(q, p))?;
    let l = dist(p, q);
    let (u0, u1) = (dot(sub(a, p), d), dot(sub(b, p), d));
    let (v0, v1) = (cross(d, sub(a, p)), cross(d, sub(b, p)));
    let (mut t0, mut t1) = (0.0f64, 1.0f64);
    for (x0, x1, lo, hi) in [(u0, u1, trim, l - trim), (v0, v1, -lat, lat)] {
        let dx = x1 - x0;
        if dx.abs() < 1e-12 {
            if x0 < lo || x0 > hi {
                return None;
            }
            continue;
        }
        let (s0, s1) = ((lo - x0) / dx, (hi - x0) / dx);
        t0 = t0.max(s0.min(s1));
        t1 = t1.min(s0.max(s1));
    }
    (t1 > t0).then_some((t0, t1))
}

/// Where `a` → `b` crosses `p` → `q`: the parameter on `a` → `b`.
fn crossing(a: P, b: P, p: P, q: P) -> Option<f64> {
    let (r, s) = (sub(b, a), sub(q, p));
    let den = cross(r, s);
    if den.abs() < 1e-12 {
        return None;
    }
    let (t, u) = (cross(sub(p, a), s) / den, cross(sub(p, a), r) / den);
    ((0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u)).then_some(t)
}

/// A barrier line with its length along.
struct Line {
    tile: TileKey,
    index: usize,
    kind: ObstacleKind,
    rank: u8,
    height_m: f32,
    pts: Vec<P>,
    along: Vec<f64>,
}

impl Line {
    fn len(&self) -> f64 {
        *self.along.last().unwrap_or(&0.0)
    }

    fn at(&self, s: f64) -> P {
        let k = self
            .along
            .partition_point(|x| *x <= s)
            .clamp(1, self.pts.len() - 1);
        let (s0, s1) = (self.along[k - 1], self.along[k]);
        let t = if s1 > s0 { (s - s0) / (s1 - s0) } else { 0.0 };
        lerp(self.pts[k - 1], self.pts[k], t.clamp(0.0, 1.0))
    }

    /// The nearest place to `c`: distance and length along.
    fn nearest(&self, c: P) -> (f64, f64) {
        let mut best = (f64::INFINITY, 0.0);
        for (k, w) in self.pts.windows(2).enumerate() {
            let d = sub(w[1], w[0]);
            let l2 = dot(d, d);
            let t = if l2 > 0.0 {
                (dot(sub(c, w[0]), d) / l2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let q = lerp(w[0], w[1], t);
            let e = dist(c, q);
            if e < best.0 - 1e-9 {
                best = (e, self.along[k] + (self.along[k + 1] - self.along[k]) * t);
            }
        }
        best
    }

    /// Walking from `s` (inside the circle of radius `r` round `c`)
    /// forwards or backwards: where the line leaves the circle, or its end.
    fn leaves(&self, s: f64, forward: bool, c: P, r: f64) -> Exit {
        let n = self.pts.len();
        let mut p = self.at(s);
        let mut at = s;
        let next = self.along.partition_point(|x| *x <= s);
        let order: Vec<usize> = if forward {
            (next..n).collect()
        } else {
            (0..next.min(n))
                .rev()
                .filter(|&k| self.along[k] < s)
                .collect()
        };
        for k in order {
            let q = self.pts[k];
            if dist(q, c) > r {
                // |p + t (q − p) − c| = r, the way out.
                let (d, f) = (sub(q, p), sub(p, c));
                let (a, b, e) = (dot(d, d), 2.0 * dot(f, d), dot(f, f) - r * r);
                let t = if a > 0.0 {
                    ((-b + (b * b - 4.0 * a * e).max(0.0).sqrt()) / (2.0 * a)).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                return Exit {
                    s: at + (self.along[k] - at) * t,
                    p: lerp(p, q, t),
                    end: false,
                };
            }
            p = q;
            at = self.along[k];
        }
        Exit {
            s: at,
            p,
            end: true,
        }
    }

    /// Which of two lines on each other stays: by kind, then the longer,
    /// then by place.
    fn beats(&self, o: &Line) -> bool {
        let key = |l: &Line| {
            let (a, b) = (l.pts[0], l.pts[l.pts.len() - 1]);
            (a[0] + b[0], a[1] + b[1], l.pts.len())
        };
        if self.rank != o.rank {
            return self.rank > o.rank;
        }
        if (self.len() - o.len()).abs() > 0.01 {
            return self.len() > o.len();
        }
        let (a, b) = (key(self), key(o));
        a.0.total_cmp(&b.0)
            .then(a.1.total_cmp(&b.1))
            .then(a.2.cmp(&b.2))
            .then((o.tile, o.index).cmp(&(self.tile, self.index)))
            .is_gt()
    }
}

#[derive(Clone, Copy)]
struct Exit {
    s: f64,
    p: P,
    /// The line ends inside the circle.
    end: bool,
}

/// A point barrier that can open a line.
struct Gate {
    tile: TileKey,
    index: usize,
    p: PointObstacle,
    /// On its line (the mapped point moved onto it).
    c: P,
    width: f64,
    stretch: bool,
    /// It opens a line here (not one set before, none without a line).
    opens: bool,
    /// The most the radius of its opening may be (a gate beside it).
    max_half: f64,
}

impl Gate {
    /// The order in which gates in one opening stay.
    fn order(&self) -> (u8, i64, i64, TileKey, usize) {
        let k = match self.p.kind {
            ObstacleKind::Gate => 0,
            ObstacleKind::LiftGate => 1,
            ObstacleKind::CycleBarrier => 2,
            _ => 3,
        };
        let mm = |v: f64| (v * 1000.0).round() as i64;
        (k, mm(self.c[0]), mm(self.c[1]), self.tile, self.index)
    }
}

/// A set gate: what it became and what it cuts.
struct Set {
    feet: Option<[P; 2]>,
    point: PointObstacle,
    /// (line, from, to) along the lines.
    cuts: Vec<(usize, f64, f64)>,
    /// The gate ways it is.
    ways: Vec<usize>,
}

/// What was changed (for the build log).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OpenStats {
    /// Point barriers set in a line, the line opened.
    pub gates_set: usize,
    /// Gate ways that are one with their node.
    pub gate_ways: usize,
    /// Gates left out: another one is in the opening.
    pub gates_dropped: usize,
    /// Lines cut (or left out whole) at a gate or another line.
    pub lines_cut: usize,
}

impl OpenStats {
    fn add(&mut self, o: Self) {
        self.gates_set += o.gates_set;
        self.gate_ways += o.gate_ways;
        self.gates_dropped += o.gates_dropped;
        self.lines_cut += o.lines_cut;
    }

    /// One line for the build log.
    pub fn summary(&self) -> String {
        format!(
            "no fence in a fence (OBST): {} gates set in their line, {} gate ways one with their node, {} second gates in an opening left out, {} lines cut",
            self.gates_set, self.gate_ways, self.gates_dropped, self.lines_cut
        )
    }
}

/// What a tile's obstacles become: the changed points and lines by index.
#[derive(Default)]
struct Changes {
    points: BTreeMap<usize, Option<PointObstacle>>,
    lines: BTreeMap<usize, Vec<LineObstacle>>,
    stats: OpenStats,
}

impl Changes {
    fn apply(mut self, t: &TileObstacles) -> TileObstacles {
        let mut out = TileObstacles {
            points: Vec::with_capacity(t.points.len()),
            lines: Vec::with_capacity(t.lines.len() + 4),
            trees: t.trees.clone(),
        };
        for (i, p) in t.points.iter().enumerate() {
            match self.points.remove(&i) {
                Some(q) => out.points.extend(q),
                None => out.points.push(*p),
            }
        }
        for (i, l) in t.lines.iter().enumerate() {
            match self.lines.remove(&i) {
                Some(q) => out.lines.extend(q),
                None => out.lines.push(l.clone()),
            }
        }
        out
    }
}

/// The barrier lines and gates looked at together.
#[derive(Default)]
struct Barriers {
    lines: Vec<Line>,
    gates: Vec<Gate>,
    /// Line segments by [`CELL_M`] cell.
    cells: HashMap<(i32, i32), Vec<(u32, u32)>>,
}

fn cells_of(a: P, b: P, m: f64) -> impl Iterator<Item = (i32, i32)> {
    let f = |v: f64| (v / CELL_M).floor() as i32;
    let (x0, x1) = (f(a[0].min(b[0]) - m), f(a[0].max(b[0]) + m));
    let (z0, z1) = (f(a[1].min(b[1]) - m), f(a[1].max(b[1]) + m));
    (z0..=z1).flat_map(move |z| (x0..=x1).map(move |x| (x, z)))
}

type Bounds = [f64; 4];
const NOWHERE: Bounds = [
    f64::INFINITY,
    f64::INFINITY,
    f64::NEG_INFINITY,
    f64::NEG_INFINITY,
];

fn grow(b: &mut Bounds, p: P) {
    *b = [
        b[0].min(p[0]),
        b[1].min(p[1]),
        b[2].max(p[0]),
        b[3].max(p[1]),
    ];
}

fn meet(a: &Bounds, b: &Bounds, m: f64) -> bool {
    a[0] <= b[2] + m && b[0] <= a[2] + m && a[1] <= b[3] + m && b[1] <= a[3] + m
}

fn line_bounds(l: &LineObstacle) -> Bounds {
    let mut b = NOWHERE;
    for p in &l.points {
        grow(&mut b, wide(*p));
    }
    b
}

/// The box round a tile's barrier lines and gates.
fn tile_bounds(t: &TileObstacles) -> Bounds {
    let mut b = NOWHERE;
    for l in t.lines.iter().filter(|l| line_rank(l.kind).is_some()) {
        for p in &l.points {
            grow(&mut b, wide(*p));
        }
    }
    for p in t.points.iter().filter(|p| opening(p).is_some()) {
        grow(&mut b, wide(p.pos));
    }
    b
}

impl Barriers {
    /// Takes a tile's barriers in, those within reach of `near` (all with
    /// `None`).
    fn add(&mut self, tile: TileKey, t: &TileObstacles, near: Option<&Bounds>) {
        for (index, l) in t.lines.iter().enumerate() {
            let Some(rank) = line_rank(l.kind) else {
                continue;
            };
            if near.is_some_and(|b| !meet(&line_bounds(l), b, 2.0 * REACH_M)) {
                continue;
            }
            let mut pts: Vec<P> = l.points.iter().map(|p| wide(*p)).collect();
            pts.dedup();
            if pts.len() < 2 {
                continue;
            }
            let mut along = vec![0.0];
            for w in pts.windows(2) {
                along.push(along[along.len() - 1] + dist(w[0], w[1]));
            }
            self.lines.push(Line {
                tile,
                index,
                kind: l.kind,
                rank,
                height_m: l.height_m,
                pts,
                along,
            });
        }
        for (index, p) in t.points.iter().enumerate() {
            let Some((width, stretch)) = opening(p) else {
                continue;
            };
            let c = wide(p.pos);
            if near.is_some_and(|b| !meet(&[c[0], c[1], c[0], c[1]], b, REACH_M)) {
                continue;
            }
            self.gates.push(Gate {
                tile,
                index,
                p: *p,
                c,
                width,
                stretch,
                opens: false,
                max_half: f64::INFINITY,
            });
        }
    }

    /// The lines and gates in the order of their tiles, the segments' grid,
    /// and which gates open a line.
    fn finish(&mut self) {
        self.lines.sort_by_key(|l| (l.tile, l.index));
        self.gates.sort_by_key(|g| (g.tile, g.index));
        for (i, l) in self.lines.iter().enumerate() {
            for (k, w) in l.pts.windows(2).enumerate() {
                for c in cells_of(w[0], w[1], 0.0) {
                    self.cells.entry(c).or_default().push((i as u32, k as u32));
                }
            }
        }
        for i in 0..self.gates.len() {
            let g = &self.gates[i];
            if g.p.flags & IN_LINE != 0 {
                continue;
            }
            let near = self.near(g.c, g.c, g.width / 2.0, g.tile);
            // On a line, or (a gate off the road) beside one: onto it.
            let reach = if is_gate(g.p.kind) && g.p.flags & ON_ROAD == 0 {
                (g.width / 2.0).min(GATE_SPAN_M / 2.0)
            } else {
                ON_LINE_M
            };
            let mut best: Option<(f64, P)> = None;
            for &l in &near {
                let (d, s) = self.lines[l].nearest(g.c);
                if d <= reach && best.is_none_or(|b| d < b.0 - 1e-6) {
                    best = Some((d, self.lines[l].at(s)));
                }
            }
            if let Some((d, c)) = best {
                let g = &mut self.gates[i];
                g.opens = true;
                if d > JOINED_M {
                    g.c = c;
                }
            }
        }
    }

    /// The lines with a segment near the box of `a` and `b` grown by `m`,
    /// stored in `tile` or beside it.
    fn near(&self, a: P, b: P, m: f64, tile: TileKey) -> BTreeSet<usize> {
        let mut out = BTreeSet::new();
        for c in cells_of(a, b, m) {
            for &(l, _) in self.cells.get(&c).into_iter().flatten() {
                if self.lines[l as usize].tile.ring(tile) <= 1 {
                    out.insert(l as usize);
                }
            }
        }
        out
    }

    /// The gates in one opening: the lesser ones of those too close go
    /// (`true`), the others share the line between them.
    fn share(&mut self) -> Vec<bool> {
        let mut gone = vec![false; self.gates.len()];
        let mut order: Vec<usize> = (0..self.gates.len())
            .filter(|&i| self.gates[i].opens)
            .collect();
        order.sort_by_key(|&i| self.gates[i].order());
        let mut kept: Vec<usize> = Vec::new();
        for &i in &order {
            let mut half: Vec<(usize, f64, f64)> = Vec::new();
            for &j in &kept {
                let (a, b) = (&self.gates[i], &self.gates[j]);
                // Bollards and blocks stand side by side.
                if !is_gate(a.p.kind) && !is_gate(b.p.kind) {
                    continue;
                }
                let d = dist(a.c, b.c);
                let (ha, hb) = (a.width / 2.0, b.width / 2.0);
                if d >= BEND_GROW * (ha + hb) || a.tile.ring(b.tile) > 1 {
                    continue;
                }
                if d >= ha + hb {
                    // Room for both, but at a bend their openings may not
                    // grow into each other.
                    let k = d / (ha + hb);
                    half.push((j, ha * k, hb * k));
                    continue;
                }
                let least = GATE_MIN_M / 2.0;
                let split = match (a.stretch, b.stretch) {
                    (true, true) => Some((d / 2.0, d / 2.0)).filter(|s| s.0 >= least),
                    (true, false) => Some((d - hb, hb)).filter(|s| s.0 >= least),
                    (false, true) => Some((ha, d - ha)).filter(|s| s.1 >= least),
                    (false, false) => None,
                };
                match split {
                    Some((x, y)) => half.push((j, x, y)),
                    None => gone[i] = true,
                }
            }
            if gone[i] {
                continue;
            }
            for (j, x, y) in half {
                self.gates[i].max_half = self.gates[i].max_half.min(x);
                self.gates[j].max_half = self.gates[j].max_half.min(y);
            }
            kept.push(i);
        }
        gone
    }

    /// The gate ways with a gate node: per gate its ways; and the other
    /// nodes on such a way, which go.
    fn gate_ways(&self, gone: &mut [bool]) -> BTreeMap<usize, Vec<usize>> {
        let mut out: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for (l, line) in self.lines.iter().enumerate() {
            if line.kind != ObstacleKind::GateLine || line.len() > GATE_WAY_MAX_M {
                continue;
            }
            let on: Vec<(f64, usize)> = self
                .gates
                .iter()
                .enumerate()
                .filter(|(i, g)| {
                    !gone[*i]
                        && is_gate(g.p.kind)
                        && g.p.flags & IN_LINE == 0
                        && g.tile.ring(line.tile) <= 1
                })
                .filter_map(|(i, g)| {
                    let (d, _) = line.nearest(wide(g.p.pos));
                    let reach = if g.p.flags & ON_ROAD != 0 {
                        g.width / 2.0 + ROAD_ENDS_M
                    } else {
                        g.width.min(GATE_SPAN_M) / 2.0
                    };
                    (d <= reach).then_some((d, i))
                })
                .collect();
            let Some(&(_, first)) = on.iter().min_by(|a, b| {
                ((a.0 * 1000.0).round())
                    .total_cmp(&(b.0 * 1000.0).round())
                    .then(self.gates[a.1].order().cmp(&self.gates[b.1].order()))
            }) else {
                continue;
            };
            out.entry(first).or_default().push(l);
            for (d, i) in on {
                if i != first && d <= ON_LINE_M {
                    gone[i] = true;
                }
            }
        }
        out.retain(|g, _| !gone[*g]);
        out
    }

    /// A gate of its own beside a gate mapped as a way ends where that one
    /// begins; one at its post (less than half the least gate away) goes.
    fn beside_ways(&mut self, ways: &BTreeMap<usize, Vec<usize>>, gone: &mut [bool]) {
        for (&w, ls) in ways {
            let Some([a, b]) = self.set_on_ways(w, ls).feet else {
                continue;
            };
            let tile = self.gates[w].tile;
            for (i, g) in self.gates.iter_mut().enumerate() {
                if gone[i] || ways.contains_key(&i) || !g.opens || g.tile.ring(tile) > 1 {
                    continue;
                }
                let d = segment_distance(g.c, a, b);
                if d >= BEND_GROW * g.width / 2.0 {
                    continue;
                }
                if d < GATE_MIN_M / 2.0 || !g.stretch {
                    gone[i] = d < GATE_MIN_M / 2.0 || d < g.width / 2.0;
                } else {
                    g.max_half = g.max_half.min(d);
                }
            }
        }
    }

    /// Gate `i` as the ways `ways` map it: from end to end.
    fn set_on_ways(&self, i: usize, ways: &[usize]) -> Set {
        let g = &self.gates[i];
        let ends = |ls: &[usize]| -> Vec<P> {
            ls.iter()
                .flat_map(|&l| {
                    let p = &self.lines[l].pts;
                    [p[0], p[p.len() - 1]]
                })
                .collect()
        };
        let widest = |v: &[P]| -> (f64, [P; 2]) {
            let mut best = (0.0, [v[0], v[0]]);
            for (k, a) in v.iter().enumerate() {
                for b in &v[k + 1..] {
                    if dist(*a, *b) > best.0 + 1e-6 {
                        best = (dist(*a, *b), [*a, *b]);
                    }
                }
            }
            best
        };
        let mut ways = ways.to_vec();
        let all = ends(&ways);
        let (mut w, mut feet) = widest(&all);
        // Several ways are one gate when they lie in one line.
        if w > GATE_WAY_MAX_M
            || all
                .iter()
                .any(|p| segment_distance(*p, feet[0], feet[1]) > 0.5)
        {
            let near = ways
                .iter()
                .copied()
                .min_by(|&a, &b| {
                    let d = |l: usize| self.lines[l].nearest(g.c).0;
                    d(a).total_cmp(&d(b)).then(a.cmp(&b))
                })
                .expect("a gate way");
            ways = vec![near];
            (w, feet) = widest(&ends(&ways));
        }
        if w < GATE_MIN_M {
            // A ring or a dot: the gate's own size there.
            let mut s = self.set_in_line(i);
            s.ways = ways;
            return s;
        }
        Set {
            feet: Some(feet),
            point: self.placed(g, feet, None),
            cuts: Vec::new(),
            ways,
        }
    }

    /// The point of gate `g` between `feet`, at the height of the line.
    fn placed(&self, g: &Gate, feet: [P; 2], line: Option<usize>) -> PointObstacle {
        let mut p = g.p;
        let d = sub(feet[1], feet[0]);
        let mid = lerp(feet[0], feet[1], 0.5);
        p.pos = [mid[0] as f32, mid[1] as f32];
        // The way through the gate: across it.
        p.angle = (d[1].atan2(d[0]) + std::f64::consts::FRAC_PI_2).rem_euclid(std::f64::consts::PI)
            as f32;
        p.width_m = len(d) as f32;
        p.flags |= IN_LINE;
        // A gate without a height of its own is as high as its fence.
        if let Some(l) = line
            && p.kind == ObstacleKind::Gate
            && (f64::from(p.height_m) - p.kind.default_height_m()).abs() < 0.01
        {
            p.height_m = self.lines[l].height_m.clamp(0.9, 2.0);
        }
        p
    }

    /// Gate `i` set in the line it stands on: the opening's cuts, its feet
    /// at the cut ends.
    fn set_in_line(&self, i: usize) -> Set {
        let g = &self.gates[i];
        let want = g.width.min(2.0 * g.max_half);
        let mut r = want / 2.0;
        let most = (r * BEND_GROW).min(g.max_half);
        let near = self.near(g.c, g.c, most.max(g.width + ROAD_ENDS_M), g.tile);
        let (mut cuts, mut exits) = self.opening_at(g, &near, r);
        let mut feet = opposite(&exits, g.c);
        // At a bend the chord is shorter than the gate: a wider opening.
        while let Some([a, b]) = feet
            && dist(a.1, b.1) < want - 0.02
            && r < most - 1e-9
        {
            r = (r * 1.01).min(most);
            let (c, e) = self.opening_at(g, &near, r);
            let Some(f) = opposite(&e, g.c) else { break };
            (cuts, exits, feet) = (c, e, Some(f));
        }
        let on: BTreeSet<usize> = cuts.iter().map(|c| c.0).collect();
        // The highest line's height (the drawn fence beside the gate).
        let line = on
            .iter()
            .copied()
            .filter(|&l| self.lines[l].kind != ObstacleKind::GateLine)
            .min_by_key(|&l| (std::cmp::Reverse(self.lines[l].rank), l));
        if !is_gate(g.p.kind) {
            // A bollard or block stands where it is mapped.
            let mut point = g.p;
            point.flags |= IN_LINE;
            return Set {
                feet: None,
                point,
                cuts,
                ways: Vec::new(),
            };
        }
        // A free foot reaches up to the next barrier.
        let free = |to: P| -> P {
            let t = near
                .iter()
                .filter(|l| !on.contains(l))
                .flat_map(|&l| self.lines[l].pts.windows(2))
                .filter_map(|w| crossing(g.c, to, w[0], w[1]))
                .fold(1.0, f64::min);
            lerp(g.c, to, t)
        };
        let ends = match (feet, exits.first()) {
            (Some([a, b]), _) => [a.1, b.1],
            (None, Some(e)) => {
                // On a road, whose edge cut the line: from its
                // end to the end across the road, which stay as they are.
                if let Some(feet) = self.across_road(g, &near, *e) {
                    return Set {
                        feet: Some(feet),
                        point: self.placed(g, feet, line),
                        cuts: Vec::new(),
                        ways: Vec::new(),
                    };
                }
                let d = unit(sub(g.c, e.1)).unwrap_or([1.0, 0.0]);
                let h = want / 2.0;
                [e.1, free([g.c[0] + d[0] * h, g.c[1] + d[1] * h])]
            }
            // The whole line is in the opening: along it.
            (None, None) => {
                let d = cuts
                    .first()
                    .and_then(|&(l, a, b)| {
                        let l = &self.lines[l];
                        unit(sub(l.at(b), l.at(a)))
                    })
                    .unwrap_or([1.0, 0.0]);
                let h = want / 2.0;
                [
                    free([g.c[0] - d[0] * h, g.c[1] - d[1] * h]),
                    free([g.c[0] + d[0] * h, g.c[1] + d[1] * h]),
                ]
            }
        };
        Set {
            feet: Some(ends),
            point: self.placed(g, ends, line),
            cuts,
            ways: Vec::new(),
        }
    }

    /// The opening of radius `r` round gate `g`: the stretches of the lines
    /// through it (and of those joined to them inside it) and where they
    /// leave it.
    #[allow(clippy::type_complexity)]
    fn opening_at(
        &self,
        g: &Gate,
        near: &BTreeSet<usize>,
        r: f64,
    ) -> (Vec<(usize, f64, f64)>, Vec<(usize, P)>) {
        let mut cuts: Vec<(usize, f64, f64)> = Vec::new();
        let mut exits: Vec<(usize, P)> = Vec::new();
        let mut seeds: Vec<(usize, f64)> = Vec::new();
        for &l in near {
            let line = &self.lines[l];
            let (d, s) = line.nearest(g.c);
            if d <= ON_LINE_M {
                seeds.push((l, s));
                for (s, p) in [
                    (0.0, line.pts[0]),
                    (line.len(), line.pts[line.pts.len() - 1]),
                ] {
                    if dist(p, g.c) <= ON_LINE_M {
                        seeds.push((l, s));
                    }
                }
            }
        }
        let mut k = 0;
        while k < seeds.len() {
            let (l, s) = seeds[k];
            k += 1;
            if cuts
                .iter()
                .any(|c| c.0 == l && s >= c.1 - 1e-6 && s <= c.2 + 1e-6)
            {
                continue;
            }
            let line = &self.lines[l];
            let (a, b) = (line.leaves(s, false, g.c, r), line.leaves(s, true, g.c, r));
            cuts.push((l, a.s, b.s));
            for e in [a, b] {
                if !e.end {
                    exits.push((l, e.p));
                    continue;
                }
                // The line goes on as another one.
                for &m in near {
                    let o = &self.lines[m];
                    for (s, p) in [(0.0, o.pts[0]), (o.len(), o.pts[o.pts.len() - 1])] {
                        if dist(p, e.p) <= JOINED_M {
                            seeds.push((m, s));
                        }
                    }
                }
            }
        }
        (cuts, exits)
    }

    /// The feet of road gate `g`, at the end of the line it leaves at
    /// `exit`: that end and the nearest line end on the other side.
    fn across_road(&self, g: &Gate, near: &BTreeSet<usize>, exit: (usize, P)) -> Option<[P; 2]> {
        if g.p.flags & ON_ROAD == 0 {
            return None;
        }
        let ends = |l: usize| {
            let p = &self.lines[l].pts;
            [p[0], p[p.len() - 1]]
        };
        let to_g = |p: &P| dist(*p, g.c);
        let own = ends(exit.0)
            .into_iter()
            .filter(|p| to_g(p) <= ON_LINE_M)
            .min_by(|a, b| to_g(a).total_cmp(&to_g(b)))?;
        let back = unit(sub(exit.1, own))?;
        // The whole road and the cut's margin on its far side.
        let reach = g.width + ROAD_ENDS_M;
        near.iter()
            .filter(|&&l| l != exit.0 && self.lines[l].kind != ObstacleKind::GateLine)
            .flat_map(|&l| ends(l))
            .filter(|p| {
                let d = dist(*p, own);
                d >= GATE_MIN_M
                    && d <= reach.min(2.0 * g.max_half)
                    && unit(sub(*p, own)).is_some_and(|u| dot(u, back) < -0.7)
            })
            .min_by(|a, b| dist(*a, own).total_cmp(&dist(*b, own)))
            .map(|p| [own, p])
    }

    /// A gate on a road whose line was cut at the carriageway: between the
    /// line's ends on both sides, if they are there.
    fn set_on_road(&self, i: usize) -> Option<Set> {
        let g = &self.gates[i];
        if !matches!(g.p.kind, ObstacleKind::Gate | ObstacleKind::LiftGate) {
            return None;
        }
        let r = g.width / 2.0 + ROAD_ENDS_M;
        let near = self.near(g.c, g.c, r, g.tile);
        let mut ends: Vec<(usize, P)> = Vec::new();
        for l in near {
            let p = &self.lines[l].pts;
            if self.lines[l].kind == ObstacleKind::GateLine {
                continue;
            }
            for e in [p[0], p[p.len() - 1]] {
                if dist(e, g.c) <= r {
                    ends.push((l, e));
                }
            }
        }
        // The nearest end on each side.
        ends.sort_by(|a, b| dist(a.1, g.c).total_cmp(&dist(b.1, g.c)));
        let (first, d0) = (ends.first()?, unit(sub(ends.first()?.1, g.c))?);
        let other = ends
            .iter()
            .find(|e| unit(sub(e.1, g.c)).is_some_and(|d| dot(d, d0) < -0.7))?;
        let feet = [first.1, other.1];
        (dist(feet[0], feet[1]) >= GATE_MIN_M).then(|| Set {
            feet: Some(feet),
            point: self.placed(g, feet, None),
            cuts: Vec::new(),
            ways: Vec::new(),
        })
    }

    /// Every gate as it is set, `None` for one that goes.
    fn set(&mut self) -> Vec<Option<Set>> {
        let mut gone = self.share();
        let ways = self.gate_ways(&mut gone);
        self.beside_ways(&ways, &mut gone);
        let mut set: Vec<Option<Set>> = (0..self.gates.len())
            .map(|i| {
                if gone[i] {
                    return None;
                }
                let g = &self.gates[i];
                Some(match ways.get(&i) {
                    Some(w) => self.set_on_ways(i, w),
                    None if g.opens => self.set_in_line(i),
                    None => self
                        .set_on_road(i)
                        .filter(|_| g.p.flags & (IN_LINE | ON_ROAD) == ON_ROAD)
                        .unwrap_or(Set {
                            feet: gate_feet(&g.p),
                            point: g.p,
                            cuts: Vec::new(),
                            ways: Vec::new(),
                        }),
                })
            })
            .collect();
        // No two gates in each other: one that opens a line stays before one
        // hung between two lines' ends on a road, that before one in no
        // line; else by their order.
        let rank = |i: usize, s: &Set| {
            let class = if s.point.flags & IN_LINE == 0 {
                2
            } else {
                u8::from(
                    self.gates[i].p.flags & IN_LINE == 0 && s.cuts.is_empty() && s.ways.is_empty(),
                )
            };
            (class, self.gates[i].order())
        };
        let mut order: Vec<(_, usize, [P; 2])> = set
            .iter()
            .enumerate()
            .filter_map(|(i, s)| s.as_ref().and_then(|s| Some((rank(i, s), i, s.feet?))))
            .collect();
        order.sort_by_key(|a| a.0);
        let mut kept: Vec<(usize, [P; 2])> = Vec::with_capacity(order.len());
        let mut cells: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
        for (_, i, f) in order {
            // Squeezed to a slit: no gate.
            if dist(f[0], f[1]) < GATE_SLIT_M && self.gates[i].p.flags & IN_LINE == 0 {
                set[i] = None;
                continue;
            }
            let at: Vec<(i32, i32)> = cells_of(f[0], f[1], GATE_LAT_M).collect();
            let goes = at
                .iter()
                .flat_map(|c| cells.get(c).into_iter().flatten())
                .any(|&k| {
                    let (j, g) = kept[k];
                    self.gates[i].tile.ring(self.gates[j].tile) <= 1
                        && (in_each_other(f, g) || in_each_other(g, f))
                });
            if goes {
                set[i] = None;
                continue;
            }
            for c in at {
                cells.entry(c).or_default().push(kept.len());
            }
            kept.push((i, f));
        }
        // Every gate was looked at: the ends its neighbours' openings leave
        // are not new ones for it when this is done again.
        for s in set.iter_mut().flatten().filter(|s| is_gate(s.point.kind)) {
            s.point.flags |= IN_LINE;
        }
        set
    }

    /// What the tiles `of` become.
    fn changes(&mut self, of: impl Fn(TileKey) -> bool) -> BTreeMap<TileKey, Changes> {
        let set = self.set();
        let mut out: BTreeMap<TileKey, Changes> = BTreeMap::new();
        let mut cuts: Vec<Vec<(f64, f64)>> = vec![Vec::new(); self.lines.len()];
        for (g, s) in self.gates.iter().zip(&set) {
            let Some(s) = s else {
                if of(g.tile) {
                    let c = out.entry(g.tile).or_default();
                    c.points.insert(g.index, None);
                    c.stats.gates_dropped += 1;
                }
                continue;
            };
            if of(g.tile) && s.point != g.p {
                let c = out.entry(g.tile).or_default();
                c.points.insert(g.index, Some(s.point));
                c.stats.gates_set += 1;
                c.stats.gate_ways += s.ways.len();
            }
            for &(l, a, b) in &s.cuts {
                cuts[l].push((a, b));
            }
            for &l in &s.ways {
                cuts[l].push((0.0, self.lines[l].len()));
            }
            // Nothing stands in the closed gate.
            let Some([p, q]) = s.feet else { continue };
            for l in self.near(p, q, GATE_LAT_M, g.tile) {
                let line = &self.lines[l];
                for (k, w) in line.pts.windows(2).enumerate() {
                    if let Some((t0, t1)) = band(w[0], w[1], p, q, GATE_LAT_M, GATE_END_M) {
                        let (s, d) = (line.along[k], line.along[k + 1] - line.along[k]);
                        cuts[l].push((s + d * t0, s + d * t1));
                    }
                }
            }
        }
        for (i, line) in self.lines.iter().enumerate() {
            if !of(line.tile) {
                continue;
            }
            cuts[i].extend(self.overlaps(i));
            if cuts[i].is_empty() {
                continue;
            }
            let c = out.entry(line.tile).or_default();
            c.lines.insert(line.index, pieces(line, &mut cuts[i]));
            c.stats.lines_cut += 1;
        }
        out
    }

    /// The stretches of line `i` that lie on a line that stays instead.
    fn overlaps(&self, i: usize) -> Vec<(f64, f64)> {
        let line = &self.lines[i];
        let mut on: Vec<(f64, f64)> = Vec::new();
        for (k, w) in line.pts.windows(2).enumerate() {
            let mut seen: BTreeSet<(u32, u32)> = BTreeSet::new();
            for c in cells_of(w[0], w[1], ON_LINE_M) {
                seen.extend(self.cells.get(&c).into_iter().flatten().copied());
            }
            let d = sub(w[1], w[0]);
            for (j, m) in seen {
                let o = &self.lines[j as usize];
                // (A way that turns back on itself loses its later part.)
                let stays = if j as usize == i {
                    (m as usize) < k
                } else {
                    o.tile.ring(line.tile) <= 1 && o.beats(line)
                };
                if !stays {
                    continue;
                }
                let (p, q) = (o.pts[m as usize], o.pts[m as usize + 1]);
                let e = sub(q, p);
                if cross(d, e).abs() > ALONG_SIN * len(d) * len(e) {
                    continue;
                }
                if let Some((t0, t1)) = band(w[0], w[1], p, q, ON_LINE_M, 0.0) {
                    let (s, d) = (line.along[k], line.along[k + 1] - line.along[k]);
                    on.push((s + d * t0, s + d * t1));
                }
            }
        }
        let mut on = merged(&mut on, ON_LINE_M);
        on.retain(|(a, b)| b - a >= OVERLAP_MIN_M);
        on
    }
}

/// Whether two closed gates stand in each other, not only post at post.
fn in_each_other(a: [P; 2], b: [P; 2]) -> bool {
    let end = 1.5 * GATE_END_M / dist(a[0], a[1]).max(1e-9);
    band(a[0], a[1], b[0], b[1], GATE_LAT_M, 1.5 * GATE_END_M)
        .is_some_and(|(t0, t1)| t1.min(1.0 - end) > t0.max(end))
}

/// The two exits (line, point) most opposite each other seen from `c`, at
/// least 60° apart.
fn opposite(exits: &[(usize, P)], c: P) -> Option<[(usize, P); 2]> {
    let mut best: Option<(f64, [(usize, P); 2])> = None;
    for (k, a) in exits.iter().enumerate() {
        for b in &exits[k + 1..] {
            let (Some(x), Some(y)) = (unit(sub(a.1, c)), unit(sub(b.1, c))) else {
                continue;
            };
            let d = dot(x, y);
            if d <= 0.5 && best.is_none_or(|b| d < b.0 - 1e-6) {
                best = Some((d, [*a, *b]));
            }
        }
    }
    best.map(|b| b.1)
}

/// The intervals sorted, those less than `gap` apart joined.
fn merged(v: &mut [(f64, f64)], gap: f64) -> Vec<(f64, f64)> {
    v.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let mut out: Vec<(f64, f64)> = Vec::new();
    for &(a, b) in v.iter() {
        match out.last_mut() {
            Some(l) if a <= l.1 + gap => l.1 = l.1.max(b),
            _ => out.push((a, b)),
        }
    }
    out
}

/// The parts of `line` outside `cuts`.
fn pieces(line: &Line, cuts: &mut [(f64, f64)]) -> Vec<LineObstacle> {
    let mut out = Vec::new();
    let mut from = 0.0;
    let end = line.len();
    let mut keep = |a: f64, b: f64| {
        if b - a < PIECE_MIN_M {
            return;
        }
        let mut pts = vec![line.at(a)];
        pts.extend(
            line.pts
                .iter()
                .zip(&line.along)
                .filter(|(_, s)| **s > a + 1e-6 && **s < b - 1e-6)
                .map(|(p, _)| *p),
        );
        pts.push(line.at(b));
        out.push(LineObstacle {
            kind: line.kind,
            flags: 0,
            height_m: line.height_m,
            points: pts.iter().map(|p| [p[0] as f32, p[1] as f32]).collect(),
        });
    };
    for (a, b) in merged(cuts, 0.0) {
        keep(from, a);
        from = b;
    }
    keep(from, end);
    out
}

fn ring(key: TileKey) -> impl Iterator<Item = TileKey> {
    (-1..=1).flat_map(move |dz| {
        (-1..=1).map(move |dx| TileKey {
            x: key.x + dx,
            z: key.z + dz,
        })
    })
}

/// Tile `key`'s obstacles with no barrier in another one (see the module):
/// what every reader takes. Borrowed when nothing changes; `None` for a
/// tile without obstacles. The tiles round it are read where `o` has them.
pub fn resolved_tile(o: &Obstacles, key: TileKey) -> Option<Cow<'_, TileObstacles>> {
    let t = o.tiles.get(&key)?;
    let own = tile_bounds(t);
    if own[0] > own[2] {
        return Some(Cow::Borrowed(t));
    }
    let mut b = Barriers::default();
    for k in ring(key) {
        if let Some(n) = o.tiles.get(&k) {
            b.add(k, n, (k != key).then_some(&own));
        }
    }
    b.finish();
    Some(match b.changes(|k| k == key).remove(&key) {
        Some(c) => Cow::Owned(c.apply(t)),
        None => Cow::Borrowed(t),
    })
}

/// Every tile of `o` as [`resolved_tile`] gives it, stored; what changed.
/// The world builder's last step on the barriers.
pub fn open_barriers(o: &mut Obstacles, tile_size_m: f32) -> OpenStats {
    split_far_lines(o, tile_size_m);
    let new: Vec<(TileKey, TileObstacles, OpenStats)> = o
        .tiles
        .keys()
        .filter_map(|&key| {
            let t = &o.tiles[&key];
            let own = tile_bounds(t);
            if own[0] > own[2] {
                return None;
            }
            let mut b = Barriers::default();
            for k in ring(key) {
                if let Some(n) = o.tiles.get(&k) {
                    b.add(k, n, (k != key).then_some(&own));
                }
            }
            b.finish();
            let c = b.changes(|k| k == key).remove(&key)?;
            let st = c.stats;
            Some((key, c.apply(t), st))
        })
        .collect();
    let mut st = OpenStats::default();
    for (key, t, s) in new {
        st.add(s);
        o.tiles.insert(key, t);
    }
    st
}

/// The lines that reach a tile two or more away from the one they are
/// stored in, split at the tile borders, each part in its own tile: a tile
/// is resolved (and streamed) with the tiles round it only.
pub fn split_far_lines(o: &mut Obstacles, tile_size_m: f32) {
    let size = f64::from(tile_size_m);
    let mut parts: Vec<(TileKey, LineObstacle)> = Vec::new();
    for (key, t) in &mut o.tiles {
        let far = |l: &LineObstacle| {
            line_rank(l.kind).is_some()
                && l.points
                    .iter()
                    .any(|p| TileKey::containing(wide(*p), size).ring(*key) > 1)
        };
        if !t.lines.iter().any(far) {
            continue;
        }
        let (long, rest): (Vec<_>, Vec<_>) = t.lines.drain(..).partition(|l| far(l));
        t.lines = rest;
        for l in long {
            parts.extend(split_at_tiles(&l, size));
        }
    }
    for (key, l) in parts {
        o.tiles.entry(key).or_default().lines.push(l);
    }
}

fn split_at_tiles(l: &LineObstacle, size: f64) -> Vec<(TileKey, LineObstacle)> {
    let mut out: Vec<(TileKey, LineObstacle)> = Vec::new();
    for w in l.points.windows(2) {
        let (a, b) = (wide(w[0]), wide(w[1]));
        let mut ts = vec![0.0, 1.0];
        for k in 0..2 {
            let (lo, hi) = (a[k].min(b[k]), a[k].max(b[k]));
            let mut n = (lo / size).floor() + 1.0;
            while n * size < hi {
                ts.push((n * size - a[k]) / (b[k] - a[k]));
                n += 1.0;
            }
        }
        ts.sort_by(f64::total_cmp);
        for t in ts.windows(2).filter(|t| t[1] - t[0] > 1e-9) {
            let key = TileKey::containing(lerp(a, b, (t[0] + t[1]) / 2.0), size);
            let f = |t: f64| {
                let p = lerp(a, b, t);
                match t {
                    0.0 => w[0],
                    1.0 => w[1],
                    _ => [p[0] as f32, p[1] as f32],
                }
            };
            match out.last_mut() {
                Some((k, part)) if *k == key => part.points.push(f(t[1])),
                _ => out.push((
                    key,
                    LineObstacle {
                        points: vec![f(t[0]), f(t[1])],
                        ..l.clone()
                    },
                )),
            }
        }
    }
    out
}

/// A barrier standing in or on another one ([`barriers_in_barriers`]).
#[derive(Debug, Clone, PartialEq)]
pub struct InBarrier {
    pub at: [f32; 2],
    pub tile: TileKey,
    /// What stands in what: "fence in gate", "hedge on wall".
    pub what: String,
    /// How much of it (m).
    pub length_m: f64,
}

/// The test of the rule (spec 4.8.10 I23 `occupancy.barrier_in_barrier`),
/// on the obstacles as given – the detector shares only the sizes with
/// [`resolved_tile`]: every barrier line is sampled each 0.1 m against the
/// closed gates and the other lines near it, whatever tile they are stored
/// in. A line inside a gate's span (all but 0.2 m at its posts) or over a
/// bollard or block of a line, two gates in each other, and two lines on
/// each other for more than 0.6 m are findings.
pub fn barriers_in_barriers(o: &Obstacles) -> Vec<InBarrier> {
    const STEP: f64 = 0.1;
    struct Seg {
        a: P,
        b: P,
        line: usize,
    }
    let mut lines: Vec<(TileKey, &LineObstacle)> = Vec::new();
    let mut gates: Vec<(TileKey, &PointObstacle, [P; 2])> = Vec::new();
    let mut posts: Vec<(TileKey, &PointObstacle)> = Vec::new();
    for (k, t) in &o.tiles {
        lines.extend(
            t.lines
                .iter()
                .filter(|l| line_rank(l.kind).is_some())
                .map(|l| (*k, l)),
        );
        for p in &t.points {
            if let Some(f) = gate_feet(p) {
                gates.push((*k, p, f));
            } else if opening(p).is_some() {
                posts.push((*k, p));
            }
        }
    }
    let mut segs: Vec<Seg> = Vec::new();
    let mut cells: HashMap<(i32, i32), Vec<u32>> = HashMap::new();
    for (line, (_, l)) in lines.iter().enumerate() {
        for w in l.points.windows(2) {
            let (a, b) = (wide(w[0]), wide(w[1]));
            for c in cells_of(a, b, 0.0) {
                cells.entry(c).or_default().push(segs.len() as u32);
            }
            segs.push(Seg { a, b, line });
        }
    }
    let near = |a: P, b: P, m: f64| -> BTreeSet<u32> {
        cells_of(a, b, m)
            .flat_map(|c| cells.get(&c).into_iter().flatten().copied())
            .collect()
    };
    // Where `p` is beside `a` → `b`: along it and off it.
    let beside = |p: P, a: P, b: P| -> Option<(f64, f64)> {
        let d = unit(sub(b, a))?;
        Some((dot(sub(p, a), d), cross(d, sub(p, a)).abs()))
    };
    let mut out: Vec<InBarrier> = Vec::new();
    let mut gate_cells: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
    for (g, (tile, p, [a, b])) in gates.iter().enumerate() {
        let (mut on, mut n) = (BTreeMap::<usize, usize>::new(), 0);
        let l = dist(*a, *b);
        for s in near(*a, *b, 0.1) {
            let s = &segs[s as usize];
            let steps = (dist(s.a, s.b) / STEP).ceil().max(1.0) as usize;
            for k in 0..steps {
                let q = lerp(s.a, s.b, (k as f64 + 0.5) / steps as f64);
                if beside(q, *a, *b).is_some_and(|(u, v)| u > 0.2 && u < l - 0.2 && v < 0.08) {
                    *on.entry(s.line).or_default() += 1;
                    n += 1;
                }
            }
        }
        if n > 0 {
            let first = lines[*on.keys().next().expect("counted")].1;
            out.push(InBarrier {
                at: p.pos,
                tile: *tile,
                what: format!(
                    "{} in {}{}",
                    line_label(first.kind),
                    p.kind.label(),
                    if p.flags & ON_ROAD != 0 {
                        " on a road"
                    } else {
                        ""
                    }
                ),
                length_m: n as f64 * STEP,
            });
        }
        // Two gates in each other: their bars cross or lie on each other.
        let mut seen = BTreeSet::new();
        for c in cells_of(*a, *b, 0.0) {
            for &h in gate_cells.get(&c).into_iter().flatten() {
                if !seen.insert(h) {
                    continue;
                }
                let [c, d] = gates[h].2;
                let m = dist(c, d);
                let steps = (m / STEP).ceil().max(1.0) as usize;
                let inside = (0..steps)
                    .filter(|&k| {
                        let u = (k as f64 + 0.5) / steps as f64;
                        let q = lerp(c, d, u);
                        u * m > 0.2
                            && u * m < m - 0.2
                            && beside(q, *a, *b)
                                .is_some_and(|(u, v)| u > 0.2 && u < l - 0.2 && v < 0.08)
                    })
                    .count();
                if inside > 0 {
                    out.push(InBarrier {
                        at: p.pos,
                        tile: *tile,
                        what: format!("{} in {}", gates[h].1.kind.label(), p.kind.label()),
                        length_m: inside as f64 * STEP,
                    });
                }
            }
        }
        for c in cells_of(*a, *b, 0.0) {
            gate_cells.entry(c).or_default().push(g);
        }
    }
    for (tile, p) in posts {
        let c = wide(p.pos);
        let hit = near(c, c, 0.2)
            .into_iter()
            .map(|s| &segs[s as usize])
            .find(|s| segment_distance(c, s.a, s.b) < 0.2);
        if let Some(s) = hit {
            out.push(InBarrier {
                at: p.pos,
                tile,
                what: format!(
                    "{} through {}",
                    line_label(lines[s.line].1.kind),
                    p.kind.label()
                ),
                length_m: 2.0 * p.kind.radius_m(),
            });
        }
    }
    // Lines on each other: the samples of the lesser one (counted once).
    let mut pairs: BTreeMap<(usize, usize), (usize, P)> = BTreeMap::new();
    for (n, s) in segs.iter().enumerate() {
        let (len_s, d) = (dist(s.a, s.b), sub(s.b, s.a));
        if len_s < 1e-6 {
            continue;
        }
        for m in near(s.a, s.b, ON_LINE_M) {
            let o = &segs[m as usize];
            let (ka, kb) = (lines[s.line].1.kind, lines[o.line].1.kind);
            if m as usize == n || (line_rank(ka), s.line, n) > (line_rank(kb), o.line, m as usize) {
                continue;
            }
            let e = sub(o.b, o.a);
            if cross(d, e).abs() > 0.95 * ALONG_SIN * len_s * len(e) {
                continue;
            }
            let steps = (len_s / STEP).ceil() as usize;
            for k in 0..steps {
                let q = lerp(s.a, s.b, (k as f64 + 0.5) / steps as f64);
                if beside(q, o.a, o.b)
                    .is_some_and(|(u, v)| u >= 0.0 && u <= len(e) && v < 0.95 * ON_LINE_M)
                {
                    pairs.entry((s.line, o.line)).or_insert((0, q)).0 += 1;
                }
            }
        }
    }
    for ((a, b), (n, at)) in pairs {
        // (Steps shorter than 0.1 m count as one: from 0.6 m on.)
        let length_m = n as f64 * STEP;
        if length_m > OVERLAP_MIN_M + 0.1 {
            out.push(InBarrier {
                at: [at[0] as f32, at[1] as f32],
                tile: lines[a].0,
                what: format!(
                    "{} on {}",
                    line_label(lines[a].1.kind),
                    line_label(lines[b].1.kind)
                ),
                length_m,
            });
        }
    }
    out
}

fn line_label(k: ObstacleKind) -> &'static str {
    match k {
        ObstacleKind::GateLine => "gate way",
        _ => k.label(),
    }
}

/// `o` with every tile as its readers take it ([`resolved_tile`]).
pub fn as_read(o: &Obstacles) -> Obstacles {
    Obstacles {
        tree_side: o.tree_side,
        tiles: o
            .tiles
            .keys()
            .filter_map(|k| Some((*k, resolved_tile(o, *k)?.into_owned())))
            .collect(),
    }
}

#[cfg(test)]
mod tests;
