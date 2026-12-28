//! Curved tubes that flow into each other (spec 14 Phase 15, 15T, *Frames
//! and forks*): what the bikes' frames and forks are built from.
//!
//! - A [`Tube`] is a section ([`Sec`]: a super-ellipse with its own front
//!   and rear, up to a cut-off airfoil or a D) swept along a smooth line
//!   (a B-spline through a table's points), its depth held to one
//!   direction so that it never twists.
//! - A [`Body`] is a set of tubes as **one surface**: their distances
//!   blended with a fillet radius per joint, and cut back round the wheel.
//! - A [`Net`] is a tube's mesh: rows round the section, closer together
//!   where another tube joins, every vertex moved onto the body's surface
//!   and given the surface's own normal. Where two tubes join both nets
//!   lie on the same fillet with the same normals: no butted edge, and a
//!   highlight runs from one tube into the other.
//!
//! The levels of detail are the same surface with fewer rows and sides.

use std::collections::BTreeMap;
use std::f32::consts::TAU;

use glam::{Vec2, Vec3};

use crate::mesh::Parts;
use crate::steps::{finish, pause};

// --- Sections ----------------------------------------------------------------

/// A tube's section: `a` half its width, `f` / `r` its depth from the
/// line to the front and to the rear, `nf` / `nr` how square the front and
/// the rear are (2: an ellipse, 4: a rounded box), `w` how much narrower
/// the rear's end is than the middle (an airfoil's tail).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sec {
    pub a: f32,
    pub f: f32,
    pub r: f32,
    pub nf: f32,
    pub nr: f32,
    pub w: f32,
}

/// A section in millimetres: `sec(half width, front, rear, how square the
/// front, the rear, the tail's taper)`.
pub const fn sec(a: f32, f: f32, r: f32, nf: f32, nr: f32, w: f32) -> Sec {
    Sec {
        a: a * 1e-3,
        f: f * 1e-3,
        r: r * 1e-3,
        nf,
        nr,
        w,
    }
}

/// A round section of radius `r` mm.
pub const fn round(r: f32) -> Sec {
    sec(r, r, r, 2.0, 2.0, 0.0)
}

/// An oval section, half `a` wide and `b` deep (mm), `n` square.
pub const fn oval(a: f32, b: f32, n: f32) -> Sec {
    sec(a, b, b, n, n, 0.0)
}

impl Sec {
    pub fn lerp(&self, o: &Sec, t: f32) -> Sec {
        let l = |a: f32, b: f32| a + (b - a) * t;
        Sec {
            a: l(self.a, o.a),
            f: l(self.f, o.f),
            r: l(self.r, o.r),
            nf: l(self.nf, o.nf),
            nr: l(self.nr, o.nr),
            w: l(self.w, o.w),
        }
    }

    /// This section `d` larger all round (m).
    pub fn grown(&self, d: f32) -> Sec {
        Sec {
            a: self.a + d,
            f: self.f + d,
            r: self.r + d,
            ..*self
        }
    }

    /// The outline's point at `phi` (0: the right side, a quarter turn:
    /// the front), as (across, depth).
    pub fn point(&self, phi: f32) -> Vec2 {
        let (s, c) = phi.sin_cos();
        let (h, n) = if s >= 0.0 {
            (self.f, self.nf)
        } else {
            (self.r, self.nr)
        };
        let e = 2.0 / n;
        let y = h * s.signum() * s.abs().powf(e);
        let x = self.a * c.signum() * c.abs().powf(e) * self.taper(y);
        Vec2::new(x, y)
    }

    fn taper(&self, y: f32) -> f32 {
        let u = (-y / self.r).max(0.0);
        1.0 - self.w * u * u
    }

    /// The outline's outward normal at its point `q`.
    fn normal(&self, q: Vec2) -> Vec2 {
        let (h, n) = if q.y >= 0.0 {
            (self.f, self.nf)
        } else {
            (self.r, self.nr)
        };
        let t = self.taper(q.y).max(0.2);
        let w = self.a * t;
        let (x, y) = (q.x.abs() / w, q.y.abs() / h);
        let (px, py) = (x.powf(n - 1.0), y.powf(n - 1.0));
        let dt = if q.y < 0.0 {
            2.0 * self.w * (-q.y) / (self.r * self.r)
        } else {
            0.0
        };
        Vec2::new(
            px / w * q.x.signum(),
            (py / h - px * x * dt / t) * q.y.signum(),
        )
        .normalize_or(Vec2::Y)
    }

    /// The outline as points with their normals.
    fn outline(&self) -> Outline {
        std::array::from_fn(|i| {
            let q = self.point((i as f32 + 0.5) / OUTLINE as f32 * TAU);
            (q, self.normal(q))
        })
    }
}

const OUTLINE: usize = 32;
type Outline = [(Vec2, Vec2); OUTLINE];

/// How far `q` is outside the outline between `a` and `b` at `u` (negative:
/// inside): from the outline's point whose normal runs through `q`, the
/// points between two of the list on the curve that fits both normals. So
/// it is smooth near and far, and its slope is the outline's normal (the
/// second value).
fn outline_distance(a: &Outline, b: &Outline, u: f32, q: Vec2) -> (f32, Vec2) {
    let at = |i: usize| {
        let (a, b) = (&a[i % OUTLINE], &b[i % OUTLINE]);
        (a.0.lerp(b.0, u), a.1.lerp(b.1, u))
    };
    let mut best = f32::MAX;
    let mut nearest = f32::MAX;
    let mut corner = (f32::MAX, Vec2::Y);
    let (mut p0, mut n0) = at(0);
    let mut c0 = (q - p0).perp_dot(n0);
    for i in 0..OUTLINE {
        let (p1, n1) = at(i + 1);
        let c1 = (q - p1).perp_dot(n1);
        let far = q.distance_squared(p0);
        if far < nearest {
            nearest = far;
            corner = ((q - p0).dot(n0), n0);
        }
        if (c0 <= 0.0) != (c1 <= 0.0) {
            let f = |t: f32| (q - p0.lerp(p1, t)).perp_dot(n0.lerp(n1, t));
            // Two steps of false position on the quadratic.
            let (mut t0, mut t1, mut f0, mut f1) = (0.0f32, 1.0f32, c0, c1);
            for _ in 0..3 {
                let t = t0 + (t1 - t0) * f0 / (f0 - f1);
                let v = f(t);
                if (v <= 0.0) == (f0 <= 0.0) {
                    (t0, f0) = (t, v);
                } else {
                    (t1, f1) = (t, v);
                }
            }
            let t = if f0 == f1 {
                t0
            } else {
                t0 + (t1 - t0) * f0 / (f0 - f1)
            };
            let n = n0.lerp(n1, t).normalize_or(n0);
            // The curve over the chord: its slopes at both ends are the
            // normals'.
            let e = p1 - p0;
            let l = e.length().max(1e-7);
            let e = e / l;
            let out = Vec2::new(e.y, -e.x);
            let m0 = -n0.dot(e) / n0.dot(out).max(0.3);
            let m1 = -n1.dot(e) / n1.dot(out).max(0.3);
            let r = 1.0 - t;
            let rise = l * (m0 * t * r * r - m1 * t * t * r);
            let c = p0.lerp(p1, t) + out * rise;
            let d = q.distance_squared(c);
            if d < best {
                best = d;
                nearest = nearest.min(d);
                corner = ((q - c).dot(n), n);
            }
        }
        (p0, n0, c0) = (p1, n1, c1);
    }
    corner
}

// --- Lines -------------------------------------------------------------------

/// A point of a tube's line: the frame of its section there.
#[derive(Debug, Clone, Copy)]
struct Sample {
    p: Vec3,
    /// Along the line.
    t: Vec3,
    /// Across (the section's width) and to the front (its depth).
    x: Vec3,
    y: Vec3,
    sec: Sec,
}

/// A section swept along a smooth line.
#[derive(Debug, Clone)]
pub struct Tube {
    line: Vec<Sample>,
    /// The section's outline at each of them.
    outlines: Vec<Outline>,
    pub length: f32,
    /// The fillet's size where this tube meets the ones before it in the
    /// body, at its start and its end (m).
    k: [f32; 2],
    /// The largest half width or depth.
    big: f32,
    /// A capsule round the whole tube: its ends and radius.
    chord: [Vec3; 2],
    round: f32,
}

/// The points of the clamped uniform cubic B-spline of the control points
/// `c` at `n + 1` even steps, with their directions. It runs from the
/// first point to the last, straight where the points are in line, and
/// never swings beyond them.
fn spline(c: &[Vec3], n: usize) -> Vec<(Vec3, Vec3)> {
    let last = c.len() - 1;
    let ctl = |i: isize| -> Vec3 {
        // The ends pulled on: the curve starts and ends on its points.
        if i < 0 {
            c[0] * 2.0 - c[1]
        } else if i as usize > last {
            c[last] * 2.0 - c[last - 1]
        } else {
            c[i as usize]
        }
    };
    (0..=n)
        .map(|j| {
            let u = j as f32 / n as f32 * last as f32;
            let i = (u.floor() as usize).min(last - 1);
            let t = u - i as f32;
            let i = i as isize;
            let (a, b, d, e) = (ctl(i - 1), ctl(i), ctl(i + 1), ctl(i + 2));
            let (t2, t3) = (t * t, t * t * t);
            let s = 1.0 - t;
            let p = (a * (s * s * s)
                + b * (3.0 * t3 - 6.0 * t2 + 4.0)
                + d * (-3.0 * t3 + 3.0 * t2 + 3.0 * t + 1.0)
                + e * t3)
                / 6.0;
            let v = (a * (-s * s)
                + b * (3.0 * t2 - 4.0 * t)
                + d * (-3.0 * t2 + 2.0 * t + 1.0)
                + e * t2)
                * 0.5;
            (p, v.normalize_or(c[last] - c[0]))
        })
        .collect()
}

/// A section between the ones of `list` (share of the length, section) at
/// `s`: through every one of them, level there, no swing between.
fn section_at(list: &[(f32, Sec)], s: f32) -> Sec {
    if s <= list[0].0 {
        return list[0].1;
    }
    for w in list.windows(2) {
        if s <= w[1].0 {
            let t = (s - w[0].0) / (w[1].0 - w[0].0).max(1e-6);
            return w[0].1.lerp(&w[1].1, t * t * (3.0 - 2.0 * t));
        }
    }
    list[list.len() - 1].1
}

/// How far `p` is from the line between two points.
fn to_segment(p: Vec3, [a, b]: [Vec3; 2]) -> f32 {
    let e = b - a;
    let t = ((p - a).dot(e) / e.length_squared().max(1e-12)).clamp(0.0, 1.0);
    p.distance(a + e * t)
}

/// A sweep's parts: the line's control points, the direction its sections'
/// front looks to, the sections by share of the length, the fillets at its
/// start and end (m).
pub struct Sweep<'a> {
    pub path: &'a [Vec3],
    pub front: Vec3,
    pub secs: &'a [(f32, Sec)],
    pub k: [f32; 2],
}

impl Tube {
    pub fn new(s: Sweep) -> Self {
        Self::shaped(s, |_, _, sec| sec)
    }

    /// [`Tube::new`] with each section changed by `f` (its place, its
    /// front's direction): the seat tube cut back round the wheel.
    pub fn shaped(s: Sweep, f: impl Fn(Vec3, Vec3, Sec) -> Sec) -> Self {
        // A straight line needs few samples; its sections some.
        let n = if s.path.len() == 2 { 24 } else { 56 };
        let pts = if s.path.len() == 2 {
            let d = (s.path[1] - s.path[0]).normalize();
            (0..=n)
                .map(|i| (s.path[0].lerp(s.path[1], i as f32 / n as f32), d))
                .collect()
        } else {
            spline(s.path, n)
        };
        let mut at = vec![0.0f32];
        for w in pts.windows(2) {
            at.push(at[at.len() - 1] + w[0].0.distance(w[1].0));
        }
        let length = at[n];
        let line: Vec<Sample> = pts
            .iter()
            .zip(&at)
            .map(|(&(p, t), s0)| {
                let y = (s.front - t * s.front.dot(t)).normalize();
                Sample {
                    p,
                    t,
                    x: y.cross(t),
                    y,
                    sec: f(p, y, section_at(s.secs, s0 / length)),
                }
            })
            .collect();
        let big = line
            .iter()
            .map(|q| q.sec.a.max(q.sec.f).max(q.sec.r))
            .fold(0.0f32, f32::max);
        let chord = [line[0].p, line[n].p];
        let round = big
            + line
                .iter()
                .map(|q| to_segment(q.p, chord))
                .fold(0.0f32, f32::max);
        Self {
            outlines: line.iter().map(|q| q.sec.outline()).collect(),
            line,
            length,
            k: s.k,
            big,
            chord,
            round,
        }
    }

    /// A plain bar from `a` to `b` with one section.
    pub fn bar(a: Vec3, b: Vec3, front: Vec3, sec: Sec, k: f32) -> Self {
        Self::new(Sweep {
            path: &[a, b],
            front,
            secs: &[(0.0, sec)],
            k: [k, k],
        })
    }

    /// The section's frame at share `s` of the line.
    fn at(&self, s: f32) -> Sample {
        let n = self.line.len() - 1;
        let u = (s.clamp(0.0, 1.0) * n as f32).min(n as f32);
        let i = (u as usize).min(n - 1);
        self.between(i, u - i as f32)
    }

    fn between(&self, i: usize, u: f32) -> Sample {
        let (a, b) = (&self.line[i], &self.line[i + 1]);
        let t = a.t.lerp(b.t, u).normalize();
        let y = a.y.lerp(b.y, u);
        let y = (y - t * y.dot(t)).normalize();
        Sample {
            p: a.p.lerp(b.p, u),
            t,
            x: y.cross(t),
            y,
            sec: a.sec.lerp(&b.sec, u),
        }
    }

    /// The fillet's size at share `s`: none at an end (it lies inside
    /// another tube and must not push that one's side out).
    fn fillet(&self, s: f32) -> f32 {
        let u = (s.min(1.0 - s) * self.length / 0.016).clamp(0.0, 1.0);
        (self.k[0] + (self.k[1] - self.k[0]) * s) * (0.25 + 0.75 * u * u * (3.0 - 2.0 * u))
    }

    /// The line's point at share `s`, its direction, its front and its
    /// section there.
    pub fn frame(&self, s: f32) -> (Vec3, Vec3, Vec3, Sec) {
        let q = self.at(s);
        (q.p, q.t, q.y, q.sec)
    }

    /// The tube's own surface point at share `s` and angle `phi`.
    pub fn point(&self, s: f32, phi: f32) -> Vec3 {
        let q = self.at(s);
        let v = q.sec.point(phi);
        q.p + q.x * v.x + q.y * v.y
    }

    /// The section's own normal there, in its plane.
    pub fn out_of(&self, s: f32, phi: f32) -> Vec3 {
        let q = self.at(s);
        let m = q.sec.normal(q.sec.point(phi));
        q.x * m.x + q.y * m.y
    }

    /// At least how far the tube is from `p` (from a capsule round it).
    fn at_least(&self, p: Vec3) -> f32 {
        to_segment(p, self.chord) - self.round
    }

    /// The signed distance from `q` to the outline at `u` between the
    /// samples `i` and `i + 1`.
    fn beside(&self, i: usize, u: f32, q: Vec2) -> (f32, Vec2) {
        outline_distance(&self.outlines[i], &self.outlines[i + 1], u, q)
    }

    /// (Signed distance from `p` to the tube, share along it.)
    pub fn distance(&self, p: Vec3) -> (f32, f32) {
        let (d, s, _) = self.sense(p);
        (d, s)
    }

    /// [`Tube::distance`] and which way the tube's surface faces there.
    fn sense(&self, p: Vec3) -> (f32, f32, Vec3) {
        self.sense_within(p, f32::MAX).unwrap()
    }

    /// [`Tube::sense`], or nothing once it is clear that the tube is
    /// further than `most` away.
    fn sense_within(&self, p: Vec3, most: f32) -> Option<(f32, f32, Vec3)> {
        let n = self.line.len() - 1;
        // The nearest place of the line: where the plane square to it goes
        // through `p` – continuous from sample to sample.
        let mut best: Option<(f32, usize, f32)> = None;
        let mut g0 = (p - self.line[0].p).dot(self.line[0].t);
        let before = g0;
        for i in 0..n {
            let b = &self.line[i + 1];
            let g1 = (p - b.p).dot(b.t);
            if g0 >= 0.0 && g1 <= 0.0 && g0 - g1 > 1e-9 {
                let u = g0 / (g0 - g1);
                let c = self.line[i].p.lerp(b.p, u);
                let d = p.distance_squared(c);
                if best.is_none_or(|(m, _, _)| d < m) {
                    best = Some((d, i, u));
                }
            }
            g0 = g1;
        }
        let after = g0;
        // Beyond an end: the end's section and how far beyond.
        for (over, i, u) in [(-before, 0usize, 0.0f32), (after, n - 1, 1.0)] {
            if over > 0.0 {
                let c = self.line[if u == 0.0 { 0 } else { n }].p;
                let d = p.distance_squared(c);
                if best.is_none_or(|(m, _, _)| d < m) {
                    let q = self.between(i, u);
                    let v = p - q.p;
                    let (side, n) = self.beside(i, u, Vec2::new(v.dot(q.x), v.dot(q.y)));
                    let end = if u == 0.0 { -q.t } else { q.t };
                    if side <= 0.0 {
                        return Some((over, u, end));
                    }
                    let n = (q.x * n.x + q.y * n.y) * side + end * over;
                    return Some((n.length(), u, n.normalize_or(end)));
                }
            }
        }
        let (far, i, u) = best.unwrap_or((0.0, 0, 0.0));
        if far.sqrt() - 1.45 * self.big > most {
            return None;
        }
        let q = self.between(i, u);
        let v = p - q.p;
        let (d, m) = self.beside(i, u, Vec2::new(v.dot(q.x), v.dot(q.y)));
        Some((d, (i as f32 + u) / n as f32, q.x * m.x + q.y * m.y))
    }
}

impl Tube {
    /// The `g.rows` rows between `ends` that hold the shape of tube `me` of
    /// `body` best with so few: both ends, then one by one where the
    /// surface is furthest from the straight piece between the rows there
    /// are – the corner of a joint, the bend of a stay, not the straight
    /// middle of a tube. With them: which quads show anything (the surface
    /// comes out somewhere between their rows).
    fn rows_that_matter(
        &self,
        body: &Body,
        me: usize,
        g: Grid,
        ends: [f32; 2],
    ) -> (Vec<f32>, Vec<bool>) {
        const FINE: usize = 44;
        let sides = g.sides as usize;
        // A line in the bike's middle plane: its front and rear make the
        // outline from the side. Others are seen from everywhere.
        let middle = self.line.iter().all(|q| q.p.x.abs() < 1e-4);
        let reach = REACH * body.widest() + 0.006;
        let share = |i: usize| ends[0] + (ends[1] - ends[0]) * i as f32 / FINE as f32;
        // Each point as the net would have it, and whether it shows.
        let fine: Vec<Vec<(Vec3, bool)>> = (0..=FINE)
            .map(|i| {
                let s = share(i);
                (0..sides)
                    .map(|k| {
                        let own = self.point(s, g.phi(k));
                        let p = if body.distance(own).abs() < 1e-5 {
                            own
                        } else if let Some(p) = settle(body, own, self.out_of(s, g.phi(k)), reach) {
                            p
                        } else {
                            return (own, false);
                        };
                        let mine = self.distance(p).0 <= body.others(me, p, s).0 + 0.003;
                        (p, mine)
                    })
                    .collect()
            })
            .collect();
        let at = |i: usize, k: usize| fine[i][k].0;
        // The surface's largest distance from the piece between two rows,
        // and where.
        let off = |a: usize, b: usize| -> (f32, usize) {
            let mut worst = (-1.0f32, 0);
            for (i, row) in fine.iter().enumerate().take(b).skip(a + 1) {
                for k in (0..sides).filter(|&k| row[k].1) {
                    let edge = !middle || g.phi(k).sin().abs() > 0.95;
                    let d = to_segment(at(i, k), [at(a, k), at(b, k)]);
                    let d = if edge { d } else { 0.4 * d };
                    if d > worst.0 {
                        worst = (d, i);
                    }
                }
            }
            worst
        };
        let mut rows = vec![0, FINE];
        while rows.len() < g.rows as usize {
            let next = rows
                .windows(2)
                .map(|w| off(w[0], w[1]))
                .max_by(|a, b| a.0.total_cmp(&b.0));
            let Some((_, i)) = next.filter(|n| n.0 > g.off) else {
                break;
            };
            rows.insert(rows.partition_point(|&r| r < i), i);
        }
        // Then each one moved between its neighbours to where both pieces
        // are best.
        for _ in 0..3 {
            for j in 1..rows.len() - 1 {
                let (a, b) = (rows[j - 1], rows[j + 1]);
                let cost = |i: usize| off(a, i).0.max(off(i, b).0);
                let best = (a + 1..b).min_by(|&x, &y| cost(x).total_cmp(&cost(y)));
                if let Some(i) = best.filter(|&i| cost(i) < cost(rows[j])) {
                    rows[j] = i;
                }
            }
        }
        let shown = rows
            .windows(2)
            .flat_map(|w| {
                let (a, b) = (w[0], w[1]);
                let fine = &fine;
                (0..sides).map(move |k| (a..=b).any(|i| fine[i][k].1 || fine[i][(k + 1) % sides].1))
            })
            .collect();
        (rows.into_iter().map(share).collect(), shown)
    }
}

// --- Bodies ------------------------------------------------------------------

/// The room a wheel needs: a disc of `radius` and `half` its width round
/// `hub`, its edges rounded. A body is cut back to it.
#[derive(Debug, Clone, Copy)]
pub struct Clear {
    pub hub: Vec3,
    pub radius: f32,
    pub half: f32,
}

impl Clear {
    /// How far `p` is outside the wheel's room.
    pub fn distance(&self, p: Vec3) -> f32 {
        self.sense(p).0
    }

    fn sense(&self, p: Vec3) -> (f32, Vec3) {
        let v = p - self.hub;
        let rim = 0.8 * self.half;
        let flat = Vec3::new(0.0, v.y, v.z);
        let r = flat.length();
        let (out, side) = (flat / r.max(1e-6), Vec3::X * v.x.signum());
        let q = Vec2::new(r - (self.radius - rim), v.x.abs() - (self.half - rim));
        let n = if q.x > 0.0 && q.y > 0.0 {
            (out * q.x + side * q.y).normalize_or(side)
        } else if q.x > q.y {
            out
        } else {
            side
        };
        (q.max(Vec2::ZERO).length() + q.x.max(q.y).min(0.0) - rim, n)
    }
}

/// Tubes as one surface.
#[derive(Debug, Clone, Default)]
pub struct Body {
    pub tubes: Vec<Tube>,
    pub clear: Option<Clear>,
    /// Cut flat above the first point, in the second's direction, as far
    /// round it as the third says (m): a fillet does not climb over the
    /// end of the tube there.
    pub flat: Option<(Vec3, Vec3, f32)>,
}

/// The smaller of two distances with a fillet of size `k` between them.
fn blend(a: f32, b: f32, k: f32) -> f32 {
    let h = (k - (a - b).abs()).max(0.0);
    a.min(b) - h * h / (4.0 * k.max(1e-6))
}

/// The share of a fillet between two surfaces that face `a` and `b`: all of
/// it in a corner, hardly any where they lie along each other – two tubes'
/// sides in one plane stay plane instead of swelling.
fn turn_between(a: Vec3, b: Vec3) -> f32 {
    let u = ((0.98 - a.dot(b)) / 0.80).clamp(0.0, 1.0);
    0.12 + 0.88 * u * u * (3.0 - 2.0 * u)
}

/// The fillet of the cut round the wheel.
const CLEAR_K: f32 = 0.004;

impl Body {
    pub fn add(&mut self, t: Tube) -> usize {
        self.tubes.push(t);
        self.tubes.len() - 1
    }

    /// The body's shape as a number: equal bodies, equal numbers.
    pub fn key(&self) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut h = DefaultHasher::new();
        let mut put = |v: &[f32]| v.iter().for_each(|v| v.to_bits().hash(&mut h));
        for t in &self.tubes {
            put(&t.k);
            for q in &t.line {
                let s = &q.sec;
                put(&[q.p.x, q.p.y, q.p.z, q.y.x, q.y.y, q.y.z]);
                put(&[s.a, s.f, s.r, s.nf, s.nr, s.w]);
            }
        }
        if let Some(c) = &self.clear {
            put(&[c.hub.x, c.hub.y, c.hub.z, c.radius, c.half]);
        }
        if let Some((c, up, round)) = &self.flat {
            put(&[c.x, c.y, c.z, up.x, up.y, up.z, *round]);
        }
        h.finish()
    }

    /// Signed distance from `p` to the body's surface (exact on it).
    pub fn distance(&self, p: Vec3) -> f32 {
        self.field(p).0
    }

    /// [`Body::distance`] and about which way it grows.
    fn field(&self, p: Vec3) -> (f32, Vec3) {
        let mut d = f32::MAX;
        let mut n = Vec3::Y;
        for t in &self.tubes {
            let k = t.k[0].max(t.k[1]);
            if d < f32::MAX && t.at_least(p) > d + k {
                continue;
            }
            let most = if d < f32::MAX { d + k } else { d };
            let Some((e, s, m)) = t.sense_within(p, most) else {
                continue;
            };
            if d == f32::MAX {
                (d, n) = (e, m);
            } else {
                let k = t.fillet(s) * turn_between(n, m);
                let u = (0.5 + 0.5 * (d - e) / k.max(1e-6)).clamp(0.0, 1.0);
                d = blend(d, e, k);
                n = n.lerp(m, u).normalize_or(m);
            }
        }
        if let Some(c) = &self.clear {
            let (room, m) = c.sense(p);
            let (room, m) = (-room, -m);
            if room > d - CLEAR_K {
                let u = (0.5 + 0.5 * (room - d) / CLEAR_K).clamp(0.0, 1.0);
                d = -blend(-d, -room, CLEAR_K);
                n = n.lerp(m, u).normalize_or(m);
            }
        }
        if let Some((c, up, round)) = self.flat {
            let over = (p - c).dot(up);
            if over > d && p.distance(c) < round {
                (d, n) = (over, up);
            }
        }
        (d, n)
    }

    /// A quick lower bound of [`Body::distance`]: from balls round the
    /// tubes' lines (without the fillets, which reach a little further).
    pub fn at_least(&self, p: Vec3) -> f32 {
        const STEP: usize = 4;
        let mut d = f32::MAX;
        for t in &self.tubes {
            let gap = t.length / (t.line.len() - 1) as f32 * STEP as f32 * 0.6;
            if t.at_least(p) > d {
                continue;
            }
            for q in t.line.iter().step_by(STEP) {
                d = d.min(p.distance(q.p) - t.big - gap);
            }
        }
        d - 0.012
    }

    /// The surface's normal near `p`.
    pub fn normal(&self, p: Vec3) -> Vec3 {
        const H: f32 = 2.5e-4;
        let e = [
            Vec3::new(1.0, -1.0, -1.0),
            Vec3::new(-1.0, -1.0, 1.0),
            Vec3::new(-1.0, 1.0, -1.0),
            Vec3::new(1.0, 1.0, 1.0),
        ];
        e.iter()
            .map(|v| *v * self.distance(p + *v * H))
            .sum::<Vec3>()
            .normalize_or(Vec3::Y)
    }

    /// The largest fillet, and room for a cut round the wheel.
    fn widest(&self) -> f32 {
        let k = self.tubes.iter().flat_map(|t| t.k).fold(0.0f32, f32::max);
        if self.clear.is_some() { k + 0.014 } else { k }
    }

    /// The nearest other tube's distance at `p`, and the fillet size
    /// between it and tube `me`.
    fn others(&self, me: usize, p: Vec3, s: f32) -> (f32, f32) {
        let mut best = (f32::MAX, 0.0);
        for (i, t) in self.tubes.iter().enumerate() {
            if i == me || t.at_least(p) > best.0.min(0.06) {
                continue;
            }
            let Some((d, at, _)) = t.sense_within(p, best.0) else {
                continue;
            };
            if d < best.0 {
                // The later tube's fillet joins it to the earlier ones.
                let (t, s) = if i > me {
                    (t, at)
                } else {
                    (&self.tubes[me], s)
                };
                best = (d, t.fillet(s));
            }
        }
        best
    }
}

// --- Nets --------------------------------------------------------------------

/// How a net's end is closed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum End {
    /// Inside another tube: open.
    Hidden,
    /// A flat face with a bevel this wide (m; 0: a sharp edge).
    Flat(f32),
}

/// A net's size: points round the section, rows along the tube; `joint`:
/// how much closer the rows stand where another tube joins.
#[derive(Debug, Clone, Copy)]
pub struct Grid {
    pub sides: u32,
    pub rows: u32,
    pub joint: f32,
    /// How far beyond the middle of a joint the net goes on (m): the two
    /// nets overlap there on the same surface.
    pub overlap: f32,
    /// A coarse net (`joint` 0) gets rows until it is this close to the
    /// surface (m), at most `rows`.
    pub off: f32,
    /// The net ends on its joints' middle lines, edge to edge with its
    /// neighbours' nets (else whole faces lie over each other there).
    pub meet: bool,
    /// Beyond the middle of a joint the net dives this deep under the
    /// surface (m, at most): under its neighbour's flat faces, so that only
    /// the neighbour's paint is seen there.
    pub sink: f32,
}

impl Grid {
    /// The angle of side `k`: from the section's width on, or half a side
    /// further where that puts points on its front and rear (six sides:
    /// the depth exact and one flat face on each side).
    fn phi(&self, k: usize) -> f32 {
        let half = if self.sides % 4 == 2 { 0.5 } else { 0.0 };
        (k as f32 + half) / self.sides as f32 * TAU
    }
}

/// A [`Grid`] of many rows.
pub const fn grid(sides: u32, rows: u32, joint: f32) -> Grid {
    Grid {
        sides,
        rows,
        joint,
        off: 0.0,
        overlap: 0.0030,
        meet: true,
        sink: 0.0,
    }
}

/// A tube's mesh on its body's surface: `rows` × `sides` points.
#[derive(Debug, Clone)]
pub struct Net {
    pub sides: usize,
    pub rows: usize,
    pub pos: Vec<Vec3>,
    pub nrm: Vec<Vec3>,
    /// The point lies on the surface (else it is inside the body).
    pub out: Vec<bool>,
    /// The rows' shares of the length.
    pub at: Vec<f32>,
    /// The quads to draw, where the net knows better than its corners.
    shown: Option<Vec<bool>>,
    ends: [End; 2],
    axis: [Vec3; 2],
    /// The first side's angle.
    first: f32,
}

/// [`land`], or – where the slopes of two pieces meet under a joint and
/// lead nowhere – straight out along the section's normal `n` to where the
/// body ends.
fn settle(body: &Body, p: Vec3, n: Vec3, reach: f32) -> Option<Vec3> {
    const STEP: f32 = 0.0015;
    const STEPS: usize = 14;
    if let Some(q) = land(body, p, reach) {
        return Some(q);
    }
    const FAR: f32 = STEP * STEPS as f32;
    let at = |t: f32| body.distance(p + n * t);
    let inside = |t: f32| at(t) < 0.0;
    // Not a step shorter than what is certainly inside (the distance grows
    // no faster than the way, or hardly).
    let (mut a, mut b) = (0.0, 0.0);
    let mut d = at(0.0);
    if d >= 0.0 {
        return None;
    }
    while d < 0.0 {
        if b - 0.8 * d > FAR {
            return None;
        }
        (a, b) = (b, b + STEP.max(-0.8 * d));
        d = at(b);
    }
    for _ in 0..12 {
        let m = 0.5 * (a + b);
        if inside(m) { a = m } else { b = m }
    }
    Some(p + n * 0.5 * (a + b))
}

/// How far a close net's edge goes on over its neighbour's (m).
const LAP: f32 = 0.0025;
/// How steep a net dives beyond its joint ([`Grid::sink`]).
const SLOPE: f32 = 0.45;
/// How far a point of a net may move onto the surface, in fillet sizes.
const REACH: f32 = 1.3;
/// Moves `p` onto the body's surface: down the slope of the distance, so
/// that it ends at the nearest place – also in the web of an acute corner,
/// where the tube's own normal never leaves the body.
fn land(body: &Body, p: Vec3, reach: f32) -> Option<Vec3> {
    let mut q = p;
    let mut step = 1.0;
    let mut last = f32::MAX;
    for _ in 0..24 {
        let (d, n) = body.field(q);
        if d.abs() < 4e-6 {
            return Some(q);
        }
        // Deep inside: no way out is so short.
        if d < -1.25 * reach {
            return None;
        }
        if d.abs() > 0.7 * last {
            step *= 0.6;
        }
        last = d.abs();
        q -= n * d * step;
        if q.distance(p) > reach {
            return None;
        }
    }
    (body.distance(q).abs() < 1e-4).then_some(q)
}

/// Whether a quad is cut from its first to its third corner: along the
/// shorter diagonal, and there if they are alike (else the last bit of a
/// sine would choose, which differs between the platforms).
pub fn first_diagonal(p: &[Vec3; 4]) -> bool {
    p[0].distance(p[2]) <= p[1].distance(p[3]) * 1.0005 + 1e-6
}

impl Net {
    /// The net of tube `me` of `body`.
    pub fn new(body: &Body, me: usize, g: Grid, ends: [End; 2]) -> Self {
        finish(Self::new_in_steps(body, me, g, ends))
    }

    /// [`Net::new`] with a pause after every row ([`crate::steps`]).
    pub async fn new_in_steps(body: &Body, me: usize, g: Grid, ends: [End; 2]) -> Self {
        let tube = &body.tubes[me];
        const FINE: usize = 64;
        const ROUND: usize = 8;
        // Where the tube comes out of its neighbours, and where they are
        // near: the rows' spacing.
        let mut deepest = [0.0f32; FINE + 1];
        let mut weight = [0.0f32; FINE + 1];
        for i in 0..=FINE {
            let s = i as f32 / FINE as f32;
            let (mut near, mut far, mut k) = (f32::MAX, f32::MIN, 0.0f32);
            for j in 0..ROUND {
                let p = tube.point(s, j as f32 / ROUND as f32 * TAU);
                let (d, kk) = body.others(me, p, s);
                if d < near {
                    (near, k) = (d, kk);
                }
                far = far.max(d);
            }
            deepest[i] = far;
            let k = k.max(0.004);
            // The line's bend and the section's change.
            let (q0, q1) = (
                tube.at((s - 0.5 / FINE as f32).max(0.0)),
                tube.at((s + 0.5 / FINE as f32).min(1.0)),
            );
            let step = tube.length / FINE as f32;
            let bend = (q1.t - q0.t).length() / step;
            let grow = ((q1.sec.a - q0.sec.a).abs()
                + (q1.sec.f - q0.sec.f).abs()
                + (q1.sec.r - q0.sec.r).abs())
                / step;
            let joint = (1.0 - (near / k).max(0.0)).clamp(0.0, 1.0);
            weight[i] = 1.0 + (g.joint - 1.0).max(0.0) * joint.sqrt() + 0.12 * bend + 6.0 * grow;
            pause().await;
        }
        let hidden = |i: usize| deepest[i] < -0.0015;
        let mut first = 0;
        while ends[0] == End::Hidden && first + 1 < FINE && hidden(first + 1) {
            first += 1;
        }
        let mut last = FINE;
        while ends[1] == End::Hidden && last > first + 1 && hidden(last - 1) {
            last -= 1;
        }
        // Rows at equal shares of the weight.
        let mut sum = vec![0.0f32; FINE + 1];
        for i in first + 1..=last {
            sum[i] = sum[i - 1] + 0.5 * (weight[i - 1] + weight[i]);
        }
        let total = sum[last];
        let n = g.rows.max(2) as usize;
        let mut at: Vec<f32> = (0..n)
            .map(|j| {
                let want = total * j as f32 / (n - 1) as f32;
                let i = (first + 1..=last)
                    .find(|&i| sum[i] >= want - 1e-6)
                    .unwrap_or(last);
                let u = ((want - sum[i - 1]) / (sum[i] - sum[i - 1]).max(1e-9)).clamp(0.0, 1.0);
                ((i - 1) as f32 + u) / FINE as f32
            })
            .collect();
        let mut shown = None;
        if g.joint == 0.0 {
            let ends = [first, last].map(|i| i as f32 / FINE as f32);
            let (rows, quads) = tube.rows_that_matter(body, me, g, ends);
            (at, shown) = (rows, Some(quads));
        }
        // A bevelled end: a row a bevel before it, the last one drawn in.
        let mut inset = vec![0.0f32; at.len()];
        if let End::Flat(b) = ends[0]
            && b > 0.0
        {
            at[0] = b / tube.length;
            inset[0] = 0.0;
            at.insert(0, 0.0);
            inset.insert(0, b);
        }
        if let End::Flat(b) = ends[1]
            && b > 0.0
        {
            let l = at.len() - 1;
            at[l] = 1.0 - b / tube.length;
            at.push(1.0);
            inset.push(b);
        }
        let sides = g.sides as usize;
        let rows = at.len();
        let mut net = Self {
            sides,
            rows,
            pos: Vec::with_capacity(rows * sides),
            nrm: Vec::with_capacity(rows * sides),
            out: Vec::with_capacity(rows * sides),
            at,
            shown,
            ends,
            axis: [tube.at(0.0).t, tube.at(1.0).t],
            first: g.phi(0),
        };
        let reach = REACH * body.widest() + 0.006;
        let settle = |p: Vec3, n: Vec3| settle(body, p, n, reach);
        // Up to the joint's middle and a little further. The cut round the
        // wheel belongs to every tube.
        let mut sunk = vec![false; rows * sides];
        let own_side = |p: Vec3, s: f32| {
            tube.distance(p).0 <= body.others(me, p, s).0 + g.overlap
                || body.clear.is_some_and(|c| c.distance(p) < 2e-4)
        };
        for (j, inset) in inset.iter().enumerate() {
            let s = net.at[j];
            let q = tube.at(s);
            pause().await;
            for k in 0..sides {
                let v = q.sec.point(g.phi(k));
                let own = q.p + q.x * v.x + q.y * v.y;
                // The section's own normal in its plane.
                let m = q.sec.normal(v);
                let n = q.x * m.x + q.y * m.y;
                if *inset > 0.0 {
                    let axis = if j == 0 { -net.axis[0] } else { net.axis[1] };
                    net.pos.push(own - n * *inset);
                    net.nrm.push((n + axis).normalize());
                    net.out.push(true);
                    continue;
                }
                if body.distance(own).abs() < 1e-5 {
                    net.pos.push(own);
                    net.nrm.push(net.at_end(body, own, s));
                    net.out.push(true);
                    continue;
                }
                match settle(own, n) {
                    Some(p) => {
                        let mine = own_side(p, s);
                        net.pos.push(p);
                        net.nrm.push(net.at_end(body, p, s));
                        net.out.push(mine);
                    }
                    None => {
                        sunk[j * sides + k] = true;
                        net.pos.push(own);
                        net.nrm.push(n);
                        net.out.push(false);
                    }
                }
            }
        }
        // The net ends on the joint's middle line: a point beyond it moves
        // back, on the way to its neighbour on this side, to just behind
        // where the neighbour's net takes over. So the two nets meet edge
        // to edge, and no large face of one lies slanting through the
        // other's (the crumpled corner at a deep head tube).
        if net.shown.is_none() && g.meet {
            let lands = |s: f32, phi: f32| {
                settle(tube.point(s, phi), tube.out_of(s, phi)).filter(|p| own_side(*p, s))
            };
            let mine = net.out.clone();
            let turn = TAU / sides as f32;
            for i in 0..rows {
                pause().await;
                for k in 0..sides {
                    if mine[i * sides + k] || inset[i] > 0.0 {
                        continue;
                    }
                    let around = [
                        (i.wrapping_sub(1), k, 0.0),
                        (i + 1, k, 0.0),
                        (i, (k + 1) % sides, 1.0),
                        (i, (k + sides - 1) % sides, -1.0),
                        (i.wrapping_sub(1), (k + 1) % sides, 1.0),
                        (i.wrapping_sub(1), (k + sides - 1) % sides, -1.0),
                        (i + 1, (k + 1) % sides, 1.0),
                        (i + 1, (k + sides - 1) % sides, -1.0),
                    ];
                    // Deep in an acute corner no way leads out but sideways:
                    // there the net's ridge goes back along the tube to where
                    // it comes out of the corner, else both tubes' nets
                    // leave the corner's bottom open.
                    if sunk[i * sides + k] {
                        const FAR: usize = 6;
                        let own = |j: &usize| mine[j * sides + k] && inset[*j] == 0.0;
                        let up = (i + 1..rows.min(i + FAR)).find(own);
                        let down = (i.saturating_sub(FAR)..i).rev().find(own);
                        let row = match (up, down) {
                            (Some(u), Some(d)) if i - d < u - i => Some(d),
                            (None, d) => d,
                            (u, _) => u,
                        };
                        if let Some(j) = row {
                            let (mut a, mut b) = (net.at[j], net.at[i]);
                            for _ in 0..8 {
                                let m = 0.5 * (a + b);
                                if lands(m, g.phi(k)).is_some() {
                                    a = m;
                                } else {
                                    b = m;
                                }
                            }
                            if let Some(p) = lands(a, g.phi(k)) {
                                net.pos[i * sides + k] = p;
                                net.nrm[i * sides + k] = net.at_end(body, p, a);
                                continue;
                            }
                        }
                    }
                    let mut best: Option<(f32, f32, Vec3)> = None;
                    let far = net.pos[i * sides + k];
                    for (j, m, dk) in around {
                        if j >= rows || !mine[j * sides + m] || inset[j] > 0.0 {
                            continue;
                        }
                        let (s0, s1) = (net.at[j], net.at[i]);
                        let (f0, f1) = (g.phi(k) + dk * turn, g.phi(k));
                        let (mut a, mut b) = (0.0f32, 1.0f32);
                        let mut at = None;
                        for _ in 0..6 {
                            let u = 0.5 * (a + b);
                            let s = s0 + (s1 - s0) * u;
                            if let Some(p) = lands(s, f0 + (f1 - f0) * u) {
                                a = u;
                                at = Some((s, p));
                            } else {
                                b = u;
                            }
                        }
                        let from = net.pos[j * sides + m];
                        let (mut s, mut p) = at.unwrap_or((s0, from));
                        // A little further, over the neighbour's edge.
                        let u = (a + LAP / from.distance(far).max(1e-4)).min(1.0);
                        let on = (s0 + (s1 - s0) * u, f0 + (f1 - f0) * u);
                        if let Some(q) = settle(tube.point(on.0, on.1), tube.out_of(on.0, on.1))
                            && q.distance(p) < 2.0 * LAP
                        {
                            (s, p) = (on.0, q);
                        }
                        // The way that takes it back least: where three nets
                        // meet their corners reach each other.
                        let moved = p.distance_squared(far);
                        if best.is_none_or(|b| moved < b.0 * 0.999 - 1e-12) {
                            best = Some((moved, s, p));
                        }
                    }
                    if let Some((_, s, p)) = best {
                        net.pos[i * sides + k] = p;
                        net.nrm[i * sides + k] = net.at_end(body, p, s);
                    }
                }
            }
        }
        // A quad may span the end of a joint with its corners all on the
        // neighbour's side: look at its edges and its middle too.
        if net.shown.is_none() {
            let mut shown = Vec::with_capacity((rows - 1) * sides);
            for i in 0..rows - 1 {
                pause().await;
                for k in 0..sides {
                    let corners = [(i, k), (i, k + 1), (i + 1, k), (i + 1, k + 1)];
                    let some = corners.iter().any(|&(i, k)| net.out[net.index(i, k)]);
                    shown.push(
                        some || [(0.5, 0.0), (0.0, 0.5), (0.5, 0.5), (1.0, 0.5), (0.5, 1.0)]
                            .iter()
                            .any(|&(u, v)| {
                                let s = net.at[i] + u * (net.at[i + 1] - net.at[i]);
                                let phi = g.phi(k) + v / sides as f32 * TAU;
                                settle(tube.point(s, phi), tube.out_of(s, phi))
                                    .is_some_and(|p| own_side(p, s))
                            }),
                    );
                }
            }
            net.shown = Some(shown);
        }
        if g.sink > 0.0 {
            for i in 0..rows {
                let s = net.at[i];
                for (p, n) in net.pos[i * sides..(i + 1) * sides]
                    .iter_mut()
                    .zip(&net.nrm[i * sides..])
                {
                    let beyond = tube.distance(*p).0 - body.others(me, *p, s).0;
                    *p -= *n * (SLOPE * beyond).clamp(0.0, g.sink);
                }
            }
        }
        net
    }

    /// The surface's normal at `p`; at an open flat end the section's own
    /// (the surface turns into the end's face there).
    fn at_end(&self, body: &Body, p: Vec3, s: f32) -> Vec3 {
        let end = |e: usize, at: f32| self.ends[e] != End::Hidden && (s - at).abs() < 1e-4;
        if end(0, 0.0) {
            return body.normal(p + self.axis[0] * 6e-4);
        }
        if end(1, 1.0) {
            return body.normal(p - self.axis[1] * 6e-4);
        }
        body.normal(p)
    }

    pub fn index(&self, row: usize, side: usize) -> usize {
        row * self.sides + side % self.sides
    }

    /// The four corners of the quad between rows `i`, `i + 1` and sides
    /// `k`, `k + 1` in turn (outward facing), if it is drawn: not inside
    /// the body.
    pub fn quad(&self, i: usize, k: usize) -> Option<[usize; 4]> {
        let q = [
            self.index(i, k),
            self.index(i, k + 1),
            self.index(i + 1, k + 1),
            self.index(i + 1, k),
        ];
        let show = match &self.shown {
            Some(shown) => shown[i * self.sides + k],
            None => q.iter().any(|&v| self.out[v]),
        };
        show.then_some(q)
    }

    /// Draws the net, each quad in the paint slot `pick` gives it (by its
    /// normal and its middle); the flat ends in `cap`.
    pub fn emit(
        &self,
        p: &mut Parts,
        pick: impl Fn(Vec3, Vec3) -> &'static str,
        cap: &'static str,
    ) {
        self.emit_by(p, |_, n, c| pick(n, c), cap);
    }

    /// [`Net::emit`] with the paint by the quad's angle round the section
    /// first (its middle's, from the section's width on towards its front):
    /// a border between two paints that follows the tube's line.
    pub fn emit_by(
        &self,
        p: &mut Parts,
        pick: impl Fn(f32, Vec3, Vec3) -> &'static str,
        cap: &'static str,
    ) {
        let mut quads: BTreeMap<&'static str, Vec<[usize; 4]>> = BTreeMap::new();
        for i in 0..self.rows - 1 {
            for k in 0..self.sides {
                let Some(q) = self.quad(i, k) else { continue };
                let n: Vec3 = q.iter().map(|&v| self.nrm[v]).sum();
                let c: Vec3 = q.iter().map(|&v| self.pos[v]).sum::<Vec3>() / 4.0;
                let phi = self.first + (k as f32 + 0.5) / self.sides as f32 * TAU;
                quads
                    .entry(pick(phi, n.normalize_or(Vec3::Y), c))
                    .or_default()
                    .push(q);
            }
        }
        for (slot, quads) in quads {
            let mut of = vec![u32::MAX; self.pos.len()];
            let mut verts: Vec<(Vec3, Vec3)> = Vec::new();
            let mut tris: Vec<[u32; 3]> = Vec::new();
            for q in quads {
                let v = q.map(|i| {
                    if of[i] == u32::MAX {
                        of[i] = verts.len() as u32;
                        verts.push((self.pos[i], self.nrm[i]));
                    }
                    of[i]
                });
                let at = |i: usize| self.pos[q[i]];
                let two = if first_diagonal(&[0, 1, 2, 3].map(at)) {
                    [[0, 1, 2], [0, 2, 3]]
                } else {
                    [[0, 1, 3], [1, 2, 3]]
                };
                for t in two {
                    let [a, b, c] = t.map(at);
                    // A net folds where a corner's points slide past each
                    // other onto the neighbour's side: those pieces lie on
                    // the surface too and are turned to face out.
                    let n: Vec3 = t.iter().map(|&i| self.nrm[q[i]]).sum();
                    let c = (b - a).cross(c - a);
                    if c.length_squared() < 1e-18 {
                        continue;
                    }
                    let t = t.map(|i| v[i]);
                    tris.push(if c.dot(n) < 0.0 {
                        [t[0], t[2], t[1]]
                    } else {
                        t
                    });
                }
            }
            p.slot(slot).add_shaded(&verts, &tris);
        }
        for (e, row) in [(0usize, 0usize), (1, self.rows - 1)] {
            if self.ends[e] == End::Hidden {
                continue;
            }
            let ring: Vec<Vec3> = (0..self.sides)
                .map(|k| self.pos[self.index(row, k)])
                .collect();
            let tris: Vec<[u32; 3]> = (1..self.sides as u32 - 1)
                .map(|k| if e == 0 { [0, k + 1, k] } else { [0, k, k + 1] })
                .collect();
            let n = if e == 0 { -self.axis[0] } else { self.axis[1] };
            let verts: Vec<(Vec3, Vec3)> = ring.iter().map(|v| (*v, n)).collect();
            p.slot(cap).add_shaded(&verts, &tris);
        }
    }

    pub fn triangles(&self) -> usize {
        let quads = (0..self.rows - 1)
            .flat_map(|i| (0..self.sides).map(move |k| (i, k)))
            .filter(|&(i, k)| self.quad(i, k).is_some())
            .count();
        let caps = self.ends.iter().filter(|e| **e != End::Hidden).count();
        quads * 2 + caps * (self.sides - 2)
    }
}
