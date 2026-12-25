//! The heavy road vehicles (spec 14 Phase 18, 18B *Models*; realism plan
//! VS3): the city bus, the rigid and the articulated lorry, the farm
//! tractor – our own generic shapes, no make, no logo.
//!
//! A body is made of its two **ends** ([`End`]: the front with its rounded
//! corners and raked screen, the rear) and its **flanks** ([`Flank`]: the
//! sides, with round wheel openings cut out of them), which share one
//! profile (half the width by the height), so they meet without a gap.
//! Lamps, grilles, bumpers and doors are pads laid on or set into these
//! surfaces. `lod1` is drawn from the same profiles with fewer columns.

use super::*;
use crate::stable::Stable;

/// The value at `t` of a table of points, sorted by their first number.
fn at(table: &[(f32, f32)], t: f32) -> f32 {
    let mut a = table[0];
    for &b in table {
        if t <= b.0 {
            let d = b.0 - a.0;
            return if d < 1e-6 {
                b.1
            } else {
                a.1 + (b.1 - a.1) * ((t - a.0) / d).clamp(0.0, 1.0)
            };
        }
        a = b;
    }
    a.1
}

/// A grid of points as quads, each with its front towards `out` of its
/// middle.
fn sheet(s: &mut Shape, rows: &[Vec<Vec3>], out: impl Fn(Vec3) -> Vec3) {
    for r in rows.windows(2) {
        for k in 0..r[0].len() - 1 {
            let q = [r[0][k], r[0][k + 1], r[1][k + 1], r[1][k]];
            poly(s, &q, out(q.iter().copied().sum::<Vec3>() / 4.0));
        }
    }
}

/// The front or the rear of a body.
struct End<'a> {
    /// Half its outline from above, from the side inwards to the middle:
    /// x, z and how much of `lean` moves the point.
    plan: &'a [[f32; 3]],
    /// The body's half width by the height.
    side: &'a [(f32, f32)],
    /// How far a height is moved along z.
    lean: &'a [(f32, f32)],
    /// −1 the front, 1 the rear.
    out: f32,
}

impl End<'_> {
    /// The place at `x` (of the outline, at the body's widest) and `y`.
    fn at(&self, x: f32, y: f32) -> Vec3 {
        let a = x.abs();
        let mut p = self.plan[0];
        for q in self.plan {
            if a >= q[0] {
                let k = ((p[0] - a) / (p[0] - q[0]).max(1e-6)).clamp(0.0, 1.0);
                p = [a, p[1] + (q[1] - p[1]) * k, p[2] + (q[2] - p[2]) * k];
                break;
            }
            p = *q;
        }
        v3(
            x * at(self.side, y) / self.plan[0][0],
            y,
            p[1] + p[2] * at(self.lean, y),
        )
    }

    fn normal(&self, x: f32, y: f32) -> Vec3 {
        let e = 0.01;
        let u = self.at(x + e, y) - self.at(x - e, y);
        let v = self.at(x, y + e) - self.at(x, y - e);
        (u.cross(v) * self.out).normalize_or(Vec3::Z * self.out)
    }

    fn lifted(&self, x: f32, y: f32, lift: f32) -> Vec3 {
        self.at(x, y) + self.normal(x, y) * lift
    }

    /// The outline's columns from `x0` to `x1`.
    fn columns(&self, x0: f32, x1: f32) -> Vec<f32> {
        let mut xs = vec![x0, x1];
        for q in self.plan {
            xs.extend([q[0], -q[0]].iter().filter(|x| **x > x0 && **x < x1));
        }
        xs.sort_by(f32::total_cmp);
        xs.dedup_by(|a, b| (*a - *b).abs() < 1e-3);
        xs
    }

    /// The whole end between the heights `ys`; `slot` of (|x|, y) of a
    /// field's middle (`None`: open).
    fn draw(&self, p: &mut Parts, ys: &[f32], slot: impl Fn(f32, f32) -> Option<&'static str>) {
        let w = self.plan[0][0];
        let xs = self.columns(-w, w);
        for y in ys.windows(2) {
            for x in xs.windows(2) {
                let (mx, my) = (0.5 * (x[0] + x[1]), 0.5 * (y[0] + y[1]));
                if let Some(s) = slot(mx.abs(), my) {
                    let q = [
                        self.at(x[0], y[0]),
                        self.at(x[1], y[0]),
                        self.at(x[1], y[1]),
                        self.at(x[0], y[1]),
                    ];
                    poly(p.slot(s), &q, self.normal(mx, my));
                }
            }
        }
    }

    /// A field of it, lifted off it.
    fn patch(&self, s: &mut Shape, x: [f32; 2], ys: &[f32], lift: f32) {
        let xs = self.columns(x[0], x[1]);
        let rows: Vec<Vec<Vec3>> = ys
            .iter()
            .map(|y| xs.iter().map(|x| self.lifted(*x, *y, lift)).collect())
            .collect();
        let n = self.normal(0.5 * (x[0] + x[1]), 0.5 * (ys[0] + ys[ys.len() - 1]));
        let out = Vec3::Z * self.out;
        sheet(s, &rows, |_| if n.z.abs() > 0.2 { out } else { n });
    }

    /// A field with a thickness: lifted, and its edges down to the body.
    fn pad(&self, s: &mut Shape, x: [f32; 2], y: [f32; 2], lift: f32) {
        self.patch(s, x, &y, lift);
        let xs = self.columns(x[0], x[1]);
        for (y, up) in [(y[0], -Vec3::Y), (y[1], Vec3::Y)] {
            let row = |l: f32| xs.iter().map(|x| self.lifted(*x, y, l)).collect();
            sheet(s, &[row(0.0), row(lift)], |_| up);
        }
        for (x, out) in [(x[0], -Vec3::X), (x[1], Vec3::X)] {
            let q = [
                self.lifted(x, y[0], 0.0),
                self.lifted(x, y[1], 0.0),
                self.lifted(x, y[1], lift),
                self.lifted(x, y[0], lift),
            ];
            poly(s, &q, out);
        }
    }

    /// A lamp's lens on it, its node at the lens' middle.
    fn lens(
        &self,
        b: &mut Build,
        name: &str,
        slot: &'static str,
        x: [f32; 2],
        y: [f32; 2],
        lift: f32,
    ) {
        let at = self.lifted(0.5 * (x[0] + x[1]), 0.5 * (y[0] + y[1]), lift);
        let p = b.part(name, ROOT, at);
        self.patch(p.slot(slot), x, &y, lift);
    }
}

/// The flat top between two ends at the height `y`.
fn lid(s: &mut Shape, front: &End, rear: &End, y: f32) {
    let half = |e: &End| -> Vec<Vec3> { e.plan.iter().map(|q| e.at(q[0], y)).collect() };
    let mut pts = half(front);
    pts.reverse();
    pts.extend(half(rear));
    for w in pts.windows(2) {
        let m = |v: Vec3| v3(-v.x, v.y, v.z);
        poly(s, &[w[0], w[1], m(w[1]), m(w[0])], Vec3::Y);
    }
}

/// One side of a body.
struct Flank<'a> {
    side: &'a [(f32, f32)],
    /// −1 the left, 1 the right.
    s: f32,
}

impl Flank<'_> {
    fn at(&self, z: f32, y: f32, lift: f32) -> Vec3 {
        v3(self.s * (at(self.side, y) + lift), y, z)
    }

    fn quad(&self, s: &mut Shape, z: [f32; 2], y: [f32; 2], lift: f32) {
        let q = [
            self.at(z[0], y[0], lift),
            self.at(z[1], y[0], lift),
            self.at(z[1], y[1], lift),
            self.at(z[0], y[1], lift),
        ];
        poly(s, &q, Vec3::X * self.s);
    }

    /// A panel whose foot goes round the wheels (z, y, radius).
    fn over(&self, s: &mut Shape, z: [f32; 2], y: [f32; 2], wheels: &[[f32; 3]], steps: u32) {
        let mut foot = vec![(z[0], y[0])];
        for w in wheels.iter().filter(|w| w[0] > z[0] && w[0] < z[1]) {
            foot.extend(opening(*w, y[0], steps));
        }
        foot.push((z[1], y[0]));
        for f in foot.windows(2) {
            let q = [
                self.at(f[0].0, f[0].1, 0.0),
                self.at(f[1].0, f[1].1, 0.0),
                self.at(f[1].0, y[1], 0.0),
                self.at(f[0].0, y[1], 0.0),
            ];
            poly(s, &q, Vec3::X * self.s);
        }
    }

    /// A field with a thickness: from `from` to `lift` off the side.
    fn pad(&self, s: &mut Shape, z: [f32; 2], y: [f32; 2], from: f32, lift: f32) {
        self.quad(s, z, y, lift);
        for (a, b, out) in [
            ([z[0], y[0]], [z[1], y[0]], -Vec3::Y),
            ([z[0], y[1]], [z[1], y[1]], Vec3::Y),
            ([z[0], y[0]], [z[0], y[1]], -Vec3::Z),
            ([z[1], y[0]], [z[1], y[1]], Vec3::Z),
        ] {
            let q = [
                self.at(a[0], a[1], from),
                self.at(b[0], b[1], from),
                self.at(b[0], b[1], lift),
                self.at(a[0], a[1], lift),
            ];
            poly(s, &q, out);
        }
    }
}

/// The edge of a wheel's opening over the height `foot`: from its front to
/// its rear (z, y).
fn opening([z, y, r]: [f32; 3], foot: f32, steps: u32) -> Vec<(f32, f32)> {
    let low = ((foot - y) / r).clamp(0.0, 1.0).asin_st();
    let mut out = Vec::new();
    if foot < y {
        out.push((z - r, foot));
    }
    for k in 0..=steps {
        let a = low + (PI - 2.0 * low) * k as f32 / steps as f32;
        out.push((z - r * a.cos(), y + r * a.sin()));
    }
    if foot < y {
        out.push((z + r, foot));
    }
    out
}

/// The inside of a wheel's opening: its round roof from `x[0]` (inner) to
/// `x[1]`, the wall behind the wheel, and a lip round it on the body.
fn well(p: &mut Parts, s: f32, x: [f32; 2], wheel: [f32; 3], foot: f32, steps: u32) {
    let [z, y, r] = wheel;
    let edge = opening(wheel, foot, steps);
    let t = p.slot("trim");
    let side = |x: f32| -> Vec<Vec3> { edge.iter().map(|e| v3(s * x, e.1, e.0)).collect() };
    let hub = v3(s * 0.5 * (x[0] + x[1]), y - 0.3, z);
    sheet(t, &[side(x[0]), side(x[1])], |m| {
        (hub - m) * v3(0.0, 1.0, 1.0)
    });
    poly(t, &side(x[0]), Vec3::X * s);
    let wide = opening([z, y, r + 0.045], foot, steps);
    let lip = 0.012;
    let ring = |e: &[(f32, f32)]| -> Vec<Vec3> {
        e.iter().map(|e| v3(s * (x[1] + lip), e.1, e.0)).collect()
    };
    sheet(t, &[ring(&edge), ring(&wide)], |_| Vec3::X * s);
}

/// A mudguard: a plate `t` thick bent round (`z`, `y`) at `r`, from the
/// angle `a[0]` to `a[1]` (0 behind the wheel, π/2 over it, π before it).
#[allow(clippy::too_many_arguments)]
fn guard(
    p: &mut Parts,
    slot: &'static str,
    [z, y, r]: [f32; 3],
    a: [f32; 2],
    x: [f32; 2],
    t: f32,
    steps: u32,
) {
    let arc = |x: f32, r: f32| -> Vec<Vec3> {
        (0..=steps)
            .map(|k| {
                let a = a[0] + (a[1] - a[0]) * k as f32 / steps as f32;
                v3(x, y + r * a.sin(), z + r * a.cos())
            })
            .collect()
    };
    let axle = |m: Vec3| v3(0.0, m.y - y, m.z - z);
    let s = p.slot(slot);
    sheet(s, &[arc(x[0], r + t), arc(x[1], r + t)], axle);
    sheet(s, &[arc(x[0], r), arc(x[1], r)], |m| -axle(m));
    for (x, out) in [(x[0].min(x[1]), -Vec3::X), (x[0].max(x[1]), Vec3::X)] {
        sheet(s, &[arc(x, r), arc(x, r + t)], |_| out);
    }
}

/// A bent round bar (no ends: they stand in what holds them).
fn pipe(p: &mut Parts, slot: &'static str, pts: &[Vec3], r: f32, sides: u32) {
    let mut rows = Vec::new();
    let mut u = perp(pts[1] - pts[0]);
    for (k, c) in pts.iter().enumerate() {
        let before = (*c - pts[k.max(1) - 1]).normalize_or_zero();
        let after = (pts[(k + 1).min(pts.len() - 1)] - *c).normalize_or_zero();
        let t = (before + after).normalize();
        u = (u - t * u.dot(t)).normalize();
        let v = t.cross(u);
        rows.push(
            (0..=sides)
                .map(|j| {
                    let a = (j % sides) as f32 * TAU / sides as f32;
                    *c + (u * a.cos() + v * a.sin()) * r
                })
                .collect::<Vec<_>>(),
        );
    }
    let s = p.slot(slot);
    for (k, r) in rows.windows(2).enumerate() {
        let (a, d) = (pts[k], pts[k + 1] - pts[k]);
        sheet(s, r, |m| {
            m - (a + d * ((m - a).dot(d) / d.length_squared()))
        });
    }
}

/// A box without some of its faces ([`FACES`]): the ones nobody sees.
fn block(p: &mut Parts, slot: &'static str, centre: Vec3, half: Vec3, hidden: &[usize]) {
    let c = slab(
        -half.z, half.z, -half.y, half.x, -half.z, half.z, half.y, half.x,
    )
    .map(|k| centre + k);
    for (f, idx) in FACES.iter().enumerate() {
        if !hidden.contains(&f) {
            poly(p.slot(slot), &idx.map(|i| c[i]), face_normal(&c, f));
        }
    }
}

const BOTTOM: usize = 0;
const TOP: usize = 1;

/// A box from `lo` to `hi` with its upright edges and its top edge cut by
/// `c` (rounded in the light), open below.
fn pod(p: &mut Parts, slot: &'static str, lo: Vec3, hi: Vec3, c: f32) {
    let ring = |y: f32, e: f32| -> Vec<Vec3> {
        let (a, b) = (lo + Vec3::splat(e), hi - Vec3::splat(e));
        vec![
            v3(a.x + c, y, a.z),
            v3(b.x - c, y, a.z),
            v3(b.x, y, a.z + c),
            v3(b.x, y, b.z - c),
            v3(b.x - c, y, b.z),
            v3(a.x + c, y, b.z),
            v3(a.x, y, b.z - c),
            v3(a.x, y, a.z + c),
            v3(a.x + c, y, a.z),
        ]
    };
    let mid = 0.5 * (lo + hi);
    let s = p.slot(slot);
    let top = ring(hi.y, c);
    sheet(
        s,
        &[ring(lo.y, 0.0), ring(hi.y - c, 0.0), top.clone()],
        |m| {
            let mut d = m - mid;
            d.y = if m.y > hi.y - c { 0.5 } else { 0.0 };
            d
        },
    );
    poly(s, &top[..8], Vec3::Y);
}

// ---------------------------------------------------------------------
// Wheels.

/// The wheels of lorries and buses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tyres {
    /// The front axle: one tyre, the hub standing out.
    Steer,
    /// A trailer's: one wide tyre, a flat dish.
    Trailer,
    /// The driven axle: two tyres beside each other, a deep dish.
    Twin,
}

/// A wheel at `z` with its outer face at `x`, `w` wide.
#[allow(clippy::too_many_arguments)]
fn truck_wheel(
    b: &mut Build,
    name: &str,
    parent: &str,
    x: f32,
    z: f32,
    r: f32,
    w: f32,
    kind: Tyres,
) {
    let far = b.far();
    let side = x.signum();
    let centre = v3(x - side * w / 2.0, r, z);
    let p = b.part(name, parent, centre);
    let h = w / 2.0;
    if far {
        far_wheel(p, centre, side, r, h, 0.6);
        return;
    }
    // (t, the radius over the tyre's); the rim from the ring `rim` on.
    let (prof, rim): (Vec<(f32, f32)>, usize) = match kind {
        Tyres::Steer => (
            vec![
                (-h, 0.93),
                (-h + 0.04, 1.0),
                (h - 0.04, 1.0),
                (h, 0.92),
                (h, 0.63),
                (h - 0.05, 0.55),
                (h - 0.035, 0.34),
                (h + 0.02, 0.24),
                (h + 0.035, 0.16),
            ],
            4,
        ),
        Tyres::Trailer => (
            vec![
                (-h, 0.95),
                (h - 0.04, 1.0),
                (h, 0.92),
                (h, 0.63),
                (h - 0.09, 0.53),
                (h - 0.075, 0.33),
                (h - 0.02, 0.22),
            ],
            3,
        ),
        Tyres::Twin => (
            vec![
                (-h, 0.95),
                (-0.05, 1.0),
                (0.0, 0.86),
                (0.05, 1.0),
                (h - 0.04, 1.0),
                (h, 0.92),
                (h, 0.63),
                (h - 0.15, 0.50),
                (h - 0.14, 0.33),
                (h - 0.03, 0.22),
            ],
            6,
        ),
    };
    let sides = if kind == Tyres::Trailer { 16 } else { 20 };
    let prof: Vec<_> = prof.iter().map(|q| (q.0, q.1 * r, 0.0)).collect();
    Lathe::new(centre, Vec3::X * side, Vec3::Y, sides).draw(
        p,
        &prof,
        |i, _| if i < rim { "tyre" } else { "rim" },
        "tyre",
    );
    // The hub's cap is the rim's.
    let (t, rr, _) = prof[prof.len() - 1];
    Lathe::new(centre, Vec3::X * side, Vec3::Y, sides).draw(
        p,
        &[(t, rr, 0.0), (t + 0.006, 0.0, 0.0)],
        |_, _| "rim",
        "rim",
    );
}

/// A wheel in `lod1`: its tread, its side and its rim.
fn far_wheel(p: &mut Parts, centre: Vec3, side: f32, r: f32, h: f32, rim: f32) {
    let l = Lathe::new(centre, Vec3::X * side, Vec3::Y, 8);
    let ring =
        |t: f32, r: f32| -> Vec<Vec3> { (0..=8).map(|j| l.point(t, r, 0.0, j % 8)).collect() };
    let s = p.slot("tyre");
    sheet(s, &[ring(-h, r), ring(h, r)], |m| {
        (m - centre) * v3(0.0, 1.0, 1.0)
    });
    poly(s, &ring(h, r)[..8], Vec3::X * side);
    let l = Lathe::new(centre, Vec3::X * side, Vec3::Y, 6);
    let disc: Vec<Vec3> = (0..6).map(|j| l.point(h + 0.01, r * rim, 0.0, j)).collect();
    poly(p.slot("rim"), &disc, Vec3::X * side);
}

/// A tractor's wheel: a round carcass with `lugs` pairs of slanted bars, a
/// deep dish.
fn lugged_wheel(b: &mut Build, name: &str, centre: Vec3, r: f32, w: f32, sides: u32, lugs: u32) {
    let far = b.far();
    let side = centre.x.signum();
    let p = b.part(name, ROOT, centre);
    let h = w / 2.0;
    if far {
        far_wheel(p, centre, side, r, h, 0.58);
        return;
    }
    let deep = 0.075 * r;
    let c = r - deep;
    let e = r - 0.012;
    let prof = [
        (-h + 0.01, 0.90 * c, 0.0),
        (-h * 0.72, c, 0.0),
        (h * 0.72, c, 0.0),
        (h, 0.90 * c, 0.0),
        (h, 0.62 * r, 0.0),
        (h - 0.03, 0.58 * r, 0.0),
        (h * 0.25, 0.46 * r, 0.0),
        (h * 0.35, 0.22 * r, 0.0),
        (h * 0.7, 0.17 * r, 0.0),
        (h * 0.7 + 0.004, 0.0, 0.0),
    ];
    Lathe::new(centre, Vec3::X * side, Vec3::Y, sides).draw(
        p,
        &prof,
        |i, _| if i < 4 { "tyre" } else { "rim" },
        "tyre",
    );
    // The angle runs the way the wheel turns: over the top to the front.
    let on = |a: f32, r: f32, x: f32| centre + v3(x, r * a.cos(), -r * a.sin());
    let s = p.slot("tyre");
    let pitch = TAU / lugs as f32;
    for k in 0..2 * lugs {
        let half = if k % 2 == 0 { -1.0 } else { 1.0 };
        let a = 0.5 * pitch * k as f32;
        // Its inner end leads: on the ground the V's point comes first.
        let (inner, outer) = (a + 0.5 * pitch, a - 0.32 * pitch);
        let (b0, b1) = (0.15 * pitch, 0.13 * pitch);
        let (x0, x1) = (-half * 0.02, half * h);
        let foot = 0.94 * c;
        let top = [
            on(inner - b0, r, x0),
            on(inner + b0, r, x0),
            on(outer + b1, e, x1),
            on(outer - b1, e, x1),
        ];
        let low = [
            on(inner - b0, c - 0.005, x0),
            on(inner + b0, c - 0.005, x0),
            on(outer + 1.4 * b1, foot, x1),
            on(outer - 1.4 * b1, foot, x1),
        ];
        let mid = (top.iter().sum::<Vec3>() + low.iter().sum::<Vec3>()) / 8.0;
        poly(s, &top, mid - centre);
        for (i, j) in [(0, 1), (1, 2), (2, 3), (3, 0)] {
            let q = [low[i], low[j], top[j], top[i]];
            poly(s, &q, q.iter().sum::<Vec3>() / 4.0 - mid);
        }
    }
}

// ---------------------------------------------------------------------
// The city bus.

const BUS_SIDE: [(f32, f32); 8] = [
    (0.26, 1.235),
    (0.36, 1.275),
    (1.28, 1.275),
    (2.62, 1.255),
    (2.80, 1.243),
    (2.92, 1.20),
    (3.00, 1.10),
    (3.05, 0.92),
];
const BUS_Z: [f32; 2] = [-5.16, 6.05];
/// The doors on the kerb side: the front one, the middle one (z).
const BUS_DOORS: [(&str, [f32; 2]); 2] =
    [("door_front", [-5.08, -3.80]), ("door_mid", [0.0, 1.25])];
const BUS_WHEELS: [[f32; 3]; 2] = [[-3.0, 0.5, 0.585], [3.0, 0.5, 0.585]];

pub(super) fn bus(b: &mut Build) {
    let far = b.far();
    b.paint("body", 0xE9E9E4);
    b.paint("livery", 0x1F7A8C);
    let front = End {
        plan: if far {
            &[
                [1.275, -5.16, 0.0],
                [1.18, -5.56, 0.75],
                [0.62, -5.735, 1.0],
                [0.0, -5.755, 1.0],
            ]
        } else {
            &[
                [1.275, -5.16, 0.0],
                [1.258, -5.38, 0.35],
                [1.18, -5.56, 0.75],
                [1.02, -5.67, 1.0],
                [0.62, -5.735, 1.0],
                [0.0, -5.755, 1.0],
            ]
        },
        side: &BUS_SIDE,
        lean: &[
            (0.26, 0.05),
            (0.36, 0.0),
            (1.02, 0.0),
            (1.9, 0.055),
            (2.62, 0.15),
            (2.92, 0.22),
            (3.0, 0.29),
            (3.05, 0.40),
        ],
        out: -1.0,
    };
    let rear = End {
        plan: if far {
            &[[1.275, 6.05, 0.0], [1.14, 6.275, 1.0], [0.0, 6.31, 1.0]]
        } else {
            &[
                [1.275, 6.05, 0.0],
                [1.25, 6.2, 0.5],
                [1.14, 6.275, 1.0],
                [0.75, 6.30, 1.0],
                [0.0, 6.31, 1.0],
            ]
        },
        side: &BUS_SIDE,
        lean: &[
            (0.26, -0.05),
            (0.36, 0.0),
            (1.75, 0.0),
            (2.62, -0.05),
            (2.92, -0.09),
            (3.0, -0.13),
            (3.05, -0.20),
        ],
        out: 1.0,
    };
    let ys: &[f32] = if far {
        &[0.36, 1.06, 2.62, 2.92, 3.05]
    } else {
        &[
            0.26, 0.36, 1.02, 1.06, 1.28, 1.9, 2.62, 2.80, 2.92, 3.0, 3.05,
        ]
    };
    // The windscreen goes round to the pillars; over it, under the same
    // black, the destination.
    front.draw(b.root(), ys, |x, y| {
        Some(match y {
            y if y < 0.36 => "trim",
            y if (1.06..2.62).contains(&y) => {
                if x < 1.18 {
                    "glass"
                } else {
                    "trim"
                }
            }
            y if (2.62..2.92).contains(&y) && x < 1.18 => "trim",
            _ => "livery",
        })
    });
    let ys: &[f32] = if far {
        &[0.36, 1.82, 2.55, 2.92, 3.05]
    } else {
        &[0.26, 0.36, 1.28, 1.82, 2.55, 2.62, 2.80, 2.92, 3.0, 3.05]
    };
    rear.draw(b.root(), ys, |x, y| {
        Some(match y {
            y if y < 0.36 => "trim",
            y if (1.82..2.55).contains(&y) && x < 1.14 => "glass",
            _ => "livery",
        })
    });
    lid(b.root().slot("body"), &front, &rear, 3.05);
    sides(|s| bus_flank(b, s, far));
    let z = BUS_DOORS.map(|d| d.1);
    for (k, (name, _)) in BUS_DOORS.iter().enumerate() {
        bus_door(b, name, z[k]);
    }

    front.patch(
        b.root().slot("display"),
        [-0.98, 0.98],
        &[2.685, 2.855],
        0.006,
    );
    // The lamps in black housings, round the corners.
    sides(|s| {
        let x = |a: f32, c: f32| if s < 0.0 { [-c, -a] } else { [a, c] };
        let side = lr(s);
        if !far {
            front.pad(b.root().slot("trim"), x(0.66, 1.235), [0.56, 0.86], 0.008);
            rear.pad(b.root().slot("trim"), x(0.96, 1.2), [0.96, 1.66], 0.008);
        }
        front.lens(
            b,
            &format!("light_head_{side}"),
            "light_head",
            x(0.70, 1.08),
            [0.61, 0.81],
            0.022,
        );
        front.lens(
            b,
            &format!("light_indicator_f{side}"),
            "light_indicator",
            x(1.11, 1.215),
            [0.61, 0.81],
            0.022,
        );
        rear.lens(
            b,
            &format!("light_brake_{side}"),
            "light_brake",
            x(0.99, 1.135),
            [1.00, 1.36],
            0.02,
        );
        rear.lens(
            b,
            &format!("light_indicator_r{side}"),
            "light_indicator",
            x(0.99, 1.135),
            [1.40, 1.62],
            0.02,
        );
    });
    for (s, x) in [(-1.0, "l"), (1.0, "r")] {
        let (r, w) = (0.5, [0.30, 0.56]);
        truck_wheel(
            b,
            &format!("wheel_f{x}"),
            ROOT,
            s * 1.255,
            -3.0,
            r,
            w[0],
            Tyres::Steer,
        );
        truck_wheel(
            b,
            &format!("wheel_r{x}"),
            ROOT,
            s * 1.255,
            3.0,
            r,
            w[1],
            Tyres::Twin,
        );
    }
    // The units on the roof: cooling, the batteries.
    if far {
        block(
            b.root(),
            "body",
            v3(0.0, 3.17, -0.9),
            v3(0.8, 0.13, 1.4),
            &[BOTTOM],
        );
        return;
    }
    bus_details(b, &front, &rear);
}

fn bus_flank(b: &mut Build, s: f32, far: bool) {
    let f = Flank { side: &BUS_SIDE, s };
    // Between the doors.
    let ranges: Vec<[f32; 2]> = if s > 0.0 {
        vec![
            [BUS_Z[0], BUS_DOORS[0].1[0]],
            [BUS_DOORS[0].1[1], BUS_DOORS[1].1[0]],
            [BUS_DOORS[1].1[1], BUS_Z[1]],
        ]
    } else {
        vec![BUS_Z]
    };
    let panes: &[(f32, f32)] = if s > 0.0 {
        &[
            (-3.72, -2.52),
            (-2.44, -1.24),
            (-1.16, -0.08),
            (1.33, 2.43),
            (2.51, 3.61),
            (3.69, 4.79),
            (4.87, 5.86),
        ]
    } else {
        &[
            (-5.06, -4.12),
            (-4.04, -2.74),
            (-2.66, -1.36),
            (-1.28, 0.02),
            (0.10, 1.40),
            (1.48, 2.78),
            (2.86, 4.16),
            (4.24, 5.86),
        ]
    };
    let p = b.root();
    let steps = if far { 4 } else { 10 };
    for r in &ranges {
        f.over(p.slot("livery"), *r, [0.36, 1.28], &BUS_WHEELS, steps);
        // The pillars are black, the glass before them.
        f.quad(p.slot("trim"), *r, [1.28, 2.62], 0.0);
    }
    if far {
        for r in &ranges {
            let e = 0.05;
            if r[1] - r[0] > 0.5 {
                f.quad(p.slot("glass"), [r[0] + e, r[1] - e], [1.34, 2.55], 0.012);
            }
        }
        f.quad(p.slot("livery"), BUS_Z, [2.62, 2.92], 0.0);
        f.quad(p.slot("livery"), BUS_Z, [2.92, 3.05], 0.0);
        for w in BUS_WHEELS {
            let edge: Vec<Vec3> = opening(w, 0.36, 4)
                .iter()
                .map(|e| v3(s * 1.0, e.1, e.0))
                .collect();
            poly(p.slot("trim"), &edge, Vec3::X * s);
        }
        return;
    }
    for q in panes {
        f.quad(p.slot("glass"), [q.0, q.1], [1.34, 2.55], 0.006);
    }
    for y in BUS_SIDE[3..].windows(2) {
        f.quad(p.slot("livery"), BUS_Z, [y[0].0, y[1].0], 0.0);
    }
    for w in BUS_WHEELS {
        well(p, s, [0.68, 1.275], w, 0.26, steps);
    }
    // The foot of the skirt, tucked in, between the wheels.
    let (a, c) = (BUS_WHEELS[0], BUS_WHEELS[1]);
    for z in [
        [BUS_Z[0], a[0] - a[2]],
        [a[0] + a[2], c[0] - c[2]],
        [c[0] + c[2], BUS_Z[1]],
    ] {
        f.quad(p.slot("trim"), z, [0.26, 0.36], 0.0);
    }
    if s > 0.0 {
        // The line over the first windows.
        f.quad(p.slot("display"), [-3.62, -2.62], [2.42, 2.52], 0.012);
    }
}

/// A door of two leaves, glass in black frames, set back into the side.
fn bus_door(b: &mut Build, name: &str, z: [f32; 2]) {
    let far = b.far();
    let f = Flank {
        side: &BUS_SIDE,
        s: 1.0,
    };
    let y = [0.36, 2.56];
    let mid = 0.5 * (z[0] + z[1]);
    let back = -0.035;
    f.quad(b.root().slot("trim"), z, [y[1], 2.62], 0.0);
    let p = b.part(name, ROOT, f.at(mid, 1.4, back));
    if far {
        f.quad(p.slot("glass"), z, [y[0], 1.28], 0.0);
        f.quad(p.slot("glass"), z, [1.28, y[1]], 0.0);
        f.quad(p.slot("trim"), [mid - 0.03, mid + 0.03], [1.28, y[1]], 0.01);
        return;
    }
    for z in [[z[0], mid - 0.006], [mid + 0.006, z[1]]] {
        let g = p.slot("glass");
        f.quad(g, z, [y[0], 1.28], back);
        f.quad(g, z, [1.28, y[1]], back);
        let t = p.slot("trim");
        let e = 0.055;
        for (z, y) in [
            ([z[0], z[0] + e], y),
            ([z[1] - e, z[1]], y),
            ([z[0] + e, z[1] - e], [y[0], y[0] + 0.16]),
            ([z[0] + e, z[1] - e], [y[1] - e, y[1]]),
        ] {
            f.pad(t, z, y, back, back + 0.02);
        }
        // The handrail behind the glass is drawn before it: it is close.
        let c = 0.5 * (z[0] + z[1]);
        pipe(
            p,
            "metal",
            &[f.at(c, 0.95, back + 0.012), f.at(c, 1.95, back + 0.012)],
            0.013,
            4,
        );
    }
    // The opening's edges and the step.
    let p = b.root();
    let deep = -0.10;
    for (z, out) in [(z[0], Vec3::Z), (z[1], -Vec3::Z)] {
        let q = [
            f.at(z, y[0], 0.0),
            f.at(z, 1.28, 0.0),
            f.at(z, y[1], 0.0),
            f.at(z, y[1], deep),
            f.at(z, y[0], deep),
        ];
        poly(p.slot("trim"), &q, out);
    }
    for (y, slot, out) in [(y[0], "metal", Vec3::Y), (y[1], "trim", -Vec3::Y)] {
        let q = [
            f.at(z[0], y, 0.0),
            f.at(z[1], y, 0.0),
            f.at(z[1], y, deep),
            f.at(z[0], y, deep),
        ];
        poly(p.slot(slot), &q, out);
    }
}

fn bus_details(b: &mut Build, front: &End, rear: &End) {
    let p = b.root();
    pod(p, "body", v3(-0.82, 3.02, -2.4), v3(0.82, 3.33, 0.3), 0.08);
    pod(p, "body", v3(-0.7, 3.02, 2.2), v3(0.7, 3.23, 4.7), 0.07);
    for z in [-1.75, -0.35] {
        // The fans of the cooling.
        let ring: Vec<Vec3> = (0..10)
            .map(|k| {
                let a = k as f32 * TAU / 10.0;
                v3(0.42 * a.cos(), 3.336, z + 0.42 * a.sin())
            })
            .collect();
        poly(p.slot("trim"), &ring, Vec3::Y);
    }
    // The bumpers' black lips, the plates, the seam under the screen.
    let t = p.slot("trim");
    front.pad(t, [-1.22, 1.22], [0.36, 0.46], 0.02);
    front.pad(t, [-0.5, 0.5], [0.80, 0.93], 0.008);
    rear.pad(t, [-1.2, 1.2], [0.36, 0.74], 0.03);
    // The engine's cover with its louvres.
    rear.pad(t, [-0.78, 0.78], [0.84, 1.60], 0.012);
    for k in 0..6 {
        let y = 0.89 + 0.115 * k as f32;
        rear.pad(p.slot("livery"), [-0.72, 0.72], [y, y + 0.06], 0.026);
    }
    for (z, y) in [
        (front.at(0.0, 0.6).z - 0.012, 0.6),
        (rear.at(0.0, 0.55).z + 0.04, 0.55),
    ] {
        cuboid(p, all("plate"), v3(0.0, y, z), v3(0.26, 0.055, 0.006));
    }
    for x in [-1.0f32, 0.02] {
        // Wipers at rest.
        let on = |x: f32, y: f32| front.lifted(x, y, 0.025);
        pipe(
            p,
            "trim",
            &[on(x, 1.04), on(x + 0.42, 1.13), on(x + 0.92, 1.17)],
            0.011,
            4,
        );
    }
    sides(|s| {
        // The mirrors hang on arms from the roof's corners.
        let (x, z) = (s * 1.40, -5.84);
        pipe(
            p,
            "trim",
            &[
                front.at(s * 1.05, 2.86),
                v3(s * 1.24, 2.84, -5.76),
                v3(x, 2.70, z),
                v3(x, 2.44, z),
            ],
            0.024,
            5,
        );
        mirror(p, v3(x, 2.23, z), v3(0.085, 0.22, 0.05));
        // Side lamps along the skirt.
        for z in [-1.6, 1.6, 4.6] {
            block(
                p,
                "reflector",
                v3(s * 1.28, 0.62, z),
                v3(0.008, 0.025, 0.06),
                &[BOTTOM, TOP, FRONT, REAR, if s > 0.0 { LEFT } else { RIGHT }],
            );
        }
    });
}

/// A mirror's round housing with its glass behind.
fn mirror(p: &mut Parts, c: Vec3, half: Vec3) {
    let ring = |k: f32, z: f32| -> Vec<Vec3> {
        let (x, y, e) = (half.x * k, half.y * k, half.x * 0.5 * k);
        [
            (-x, -y + e),
            (-x + e, -y),
            (x - e, -y),
            (x, -y + e),
            (x, y - e),
            (x - e, y),
            (-x + e, y),
            (-x, y - e),
            (-x, -y + e),
        ]
        .iter()
        .map(|q| c + v3(q.0, q.1, z))
        .collect()
    };
    let t = p.slot("trim");
    let (a, m, r) = (ring(0.72, -half.z), ring(1.0, 0.0), ring(1.0, half.z));
    poly(t, &a[..8], -Vec3::Z);
    poly(t, &r[..8], Vec3::Z);
    sheet(t, &[a, m, r], |q| q - c);
    let g = ring(0.86, half.z + 0.004);
    poly(p.slot("glass"), &g[..8], Vec3::Z);
}

// ---------------------------------------------------------------------
// Lorries.

/// The wheels of a lorry's own axles.
const LORRY_R: f32 = 0.52;

/// A cab-over cab from `zf` to `zb`, its roof at `top`, its front axle
/// 1.3 m behind its front.
fn lorry_cab(b: &mut Build, zf: f32, zb: f32, top: f32) {
    let far = b.far();
    let side = [
        (0.36, 1.19),
        (0.46, 1.235),
        (1.0, 1.25),
        (1.8, 1.25),
        (top - 0.40, 1.20),
        (top - 0.14, 1.165),
        (top - 0.05, 1.09),
        (top, 0.95),
    ];
    let lean = [
        (0.36, 0.06),
        (0.46, 0.0),
        (1.0, 0.0),
        (1.8, 0.03),
        (top - 0.40, 0.17),
        (top - 0.14, 0.23),
        (top - 0.05, 0.28),
        (top, 0.36),
    ];
    // The windscreen from `sill` to `head`.
    let (sill, head) = (1.80, top - 0.40);
    let near_plan = [
        [1.25, zf + 0.55, 0.0],
        [1.235, zf + 0.30, 0.5],
        [1.16, zf + 0.12, 0.85],
        [0.98, zf + 0.04, 1.0],
        [0.5, zf + 0.008, 1.0],
        [0.0, zf, 1.0],
    ];
    let far_plan = [near_plan[0], near_plan[2], near_plan[5]];
    let front = End {
        plan: if far { &far_plan } else { &near_plan },
        side: &side,
        lean: &lean,
        out: -1.0,
    };
    let back = [[1.25, zb, 0.0], [0.0, zb, 0.0]];
    let rear = End {
        plan: &back,
        side: &side,
        lean: &[(0.0, 0.0)],
        out: 1.0,
    };
    let ys: Vec<f32> = if far {
        vec![0.36, 1.0, sill, head, top]
    } else {
        vec![
            0.36,
            0.46,
            0.94,
            1.0,
            sill,
            0.5 * (sill + head),
            head,
            top - 0.14,
            top - 0.05,
            top,
        ]
    };
    front.draw(b.root(), &ys, |x, y| {
        Some(match y {
            y if y < 0.46 || (0.94..1.0).contains(&y) => "trim",
            // The corners below are the steps' wells.
            y if y < 0.94 && x > 1.235 => "trim",
            y if y > sill && y < head && x < 1.16 => "glass",
            _ => "body",
        })
    });
    let p = b.root();
    rear.draw(
        p,
        &[1.0, sill, head, top - 0.14, top - 0.05, top],
        |_, _| Some("body"),
    );
    lid(p.slot("body"), &front, &rear, top);
    let axle = zf + 1.3;
    let wheel = [axle, LORRY_R, 0.63];
    let z0 = zf + 0.55;
    let steps = if far { 4 } else { 10 };
    sides(|s| {
        let f = Flank { side: &side, s };
        let b1 = p.slot("body");
        f.over(b1, [z0, zb], [1.0, sill], &[wheel], steps);
        for y in [
            [sill, head],
            [head, top - 0.14],
            [top - 0.14, top - 0.05],
            [top - 0.05, top],
        ] {
            f.quad(b1, [z0, zb], y, 0.0);
        }
        // The door's window: its front edge follows the pillar.
        let (y0, y1) = (sill - 0.06, top - 0.42);
        let pane = |e: f32, lift: f32| {
            [
                f.at(z0 + 0.06 + e, y0 + e, lift),
                f.at(z0 + 0.88 - e, y0 + e, lift),
                f.at(z0 + 0.88 - e, y1 - e, lift),
                f.at(z0 + 0.16 + e, y1 - e, lift),
            ]
        };
        poly(p.slot("trim"), &pane(0.0, 0.006), Vec3::X * s);
        poly(p.slot("glass"), &pane(0.045, 0.014), Vec3::X * s);
        if far {
            return;
        }
        // Down to the bumper: the well round the wheel, the steps before it.
        well(p, s, [0.88, 1.25], wheel, 0.60, steps);
        let t = p.slot("trim");
        f.over(t, [z0, axle + 0.9], [0.60, 1.0], &[wheel], 6);
        f.quad(t, [z0, axle - wheel[2]], [0.36, 0.60], 0.0);
        for y in [0.44, 0.80] {
            block(
                p,
                "metal",
                v3(s * 1.225, y, zf + 0.47),
                v3(0.05, 0.018, 0.15),
                &[],
            );
        }
        pipe(
            p,
            "trim",
            &[
                f.at(z0 + 0.98, 1.10, 0.0),
                f.at(z0 + 0.98, 1.14, 0.06),
                f.at(z0 + 0.98, 2.10, 0.06),
                f.at(z0 + 0.98, 2.14, 0.0),
            ],
            0.014,
            4,
        );
        // The handle, and the mirrors on their arms.
        f.pad(
            p.slot("trim"),
            [z0 + 0.70, z0 + 0.86],
            [1.60, 1.645],
            0.0,
            0.02,
        );
        let (x, z) = (s * 1.42, zf + 0.42);
        for (y, m) in [(top - 0.50, top - 0.56), (1.72, 1.80)] {
            pipe(p, "trim", &[f.at(z0, y, 0.0), v3(x, m, z)], 0.02, 4);
        }
        let mid = 0.5 * (1.80 + top - 0.56);
        mirror(
            p,
            v3(x, mid, z),
            v3(0.095, 0.5 * (top - 0.52 - 1.76), 0.055),
        );
        // The deflectors at the corners.
        let c = if s < 0.0 {
            [-1.243, -1.13]
        } else {
            [1.13, 1.243]
        };
        front.pad(p.slot("trim"), c, [1.04, sill - 0.04], 0.03);
    });
    sides(|s| {
        let x = |a: f32, c: f32| if s < 0.0 { [-c, -a] } else { [a, c] };
        let side = lr(s);
        if !far {
            front.pad(b.root().slot("trim"), x(0.62, 1.2), [0.60, 0.88], 0.008);
        }
        front.lens(
            b,
            &format!("light_head_{side}"),
            "light_head",
            x(0.65, 1.0),
            [0.64, 0.84],
            0.022,
        );
        front.lens(
            b,
            &format!("light_indicator_f{side}"),
            "light_indicator",
            x(1.03, 1.18),
            [0.64, 0.84],
            0.022,
        );
    });
    if !far {
        cab_details(b, &front, zf, zb, sill, head);
    }
}

fn cab_details(b: &mut Build, front: &End, zf: f32, zb: f32, sill: f32, head: f32) {
    let p = b.root();
    // The grille's slats, the bumper's opening, its lip.
    front.pad(p.slot("trim"), [-0.80, 0.80], [1.06, 1.66], 0.010);
    for k in 0..5 {
        let y = 1.09 + 0.115 * k as f32;
        front.pad(p.slot("trim"), [-0.76, 0.76], [y, y + 0.055], 0.035);
    }
    front.pad(p.slot("body"), [-0.82, 0.82], [1.66, 1.705], 0.03);
    front.pad(p.slot("trim"), [-0.50, 0.50], [0.64, 0.88], 0.006);
    front.pad(p.slot("trim"), [-1.15, 1.15], [0.36, 0.44], 0.02);
    cuboid(
        p,
        all("plate"),
        v3(0.0, 0.54, front.at(0.0, 0.54).z - 0.014),
        v3(0.26, 0.055, 0.006),
    );
    for x in [-0.98f32, -0.32, 0.34] {
        let on = |x: f32, y: f32| front.lifted(x, y, 0.025);
        pipe(
            p,
            "trim",
            &[on(x, sill - 0.02), on(x + 0.60, sill + 0.09)],
            0.012,
            4,
        );
    }
    // The visor over the screen.
    let xs = [-1.08f32, -0.7, 0.0, 0.7, 1.08];
    let row =
        |y: f32, lift: f32| -> Vec<Vec3> { xs.iter().map(|x| front.lifted(*x, y, lift)).collect() };
    let (a, c, d) = (
        row(head + 0.05, 0.015),
        row(head - 0.09, 0.17),
        row(head - 0.105, 0.155),
    );
    let t = p.slot("trim");
    sheet(t, &[a.clone(), c.clone()], |_| v3(0.0, 1.0, -0.5));
    sheet(t, &[c, d.clone()], |_| v3(0.0, -0.5, -1.0));
    sheet(t, &[a, d], |_| v3(0.0, -1.0, 0.5));
    // Under the cab: the engine; behind the bumper; the cab's floor.
    block(
        p,
        "trim",
        v3(0.0, 0.72, 0.5 * (zf + 0.6 + zb)),
        v3(0.46, 0.27, 0.5 * (zb - zf - 0.6)),
        &[TOP],
    );
    let q = |x: f32, y: f32, z: f32| v3(x, y, z);
    let z = zf + 0.56;
    let t = p.slot("trim");
    poly(
        t,
        &[
            q(-1.2, 0.36, z),
            q(1.2, 0.36, z),
            q(1.2, 1.0, z),
            q(-1.2, 1.0, z),
        ],
        Vec3::Z,
    );
    poly(
        t,
        &[
            q(-0.88, 1.0, z),
            q(0.88, 1.0, z),
            q(0.88, 1.0, zb),
            q(-0.88, 1.0, zb),
        ],
        -Vec3::Y,
    );
    poly(
        t,
        &[
            q(-1.25, 1.0, zf + 2.0),
            q(1.25, 1.0, zf + 2.0),
            q(1.25, 1.0, zb),
            q(-1.25, 1.0, zb),
        ],
        -Vec3::Y,
    );
}

/// The wind deflector on the cab's roof (at `top`), rising to `top + rise`
/// at `zb`.
fn deflector(b: &mut Build, zf: f32, zb: f32, top: f32, rise: f32) {
    let far = b.far();
    let len = zb - zf;
    let all_secs = [
        (0.0, 0.01, 0.86),
        (0.30, 0.42, 0.98),
        (0.62, 0.78, 1.05),
        (1.0, 1.0, 1.10),
    ];
    let secs: Vec<Vec<Vec3>> = all_secs
        .iter()
        .enumerate()
        .filter(|(k, _)| !far || k % 3 == 0 || *k == 2)
        .map(|(_, &(k, up, w))| {
            let (z, y) = (zf + len * k, top + rise * up);
            let c = (0.45 * rise * up).min(0.14);
            let half = [
                (w, top - 0.03),
                (w, y - c),
                (w - 0.35 * c, y - 0.3 * c),
                (w - 1.3 * c, y),
            ];
            half.iter()
                .map(|q| v3(q.0, q.1, z))
                .chain(half.iter().rev().map(|q| v3(-q.0, q.1, z)))
                .collect()
        })
        .collect();
    let s = b.root().slot("body");
    let core = v3(0.0, top - 0.6, 0.5 * (zf + zb) + 0.4 * len);
    sheet(s, &secs, |m| m - core);
    poly(b.root().slot("trim"), &secs[secs.len() - 1], Vec3::Z);
}

/// The frame's two beams under a load, from `z[0]` to `z[1]`.
fn beams(p: &mut Parts, z: [f32; 2], y: [f32; 2]) {
    for s in [-1.0, 1.0] {
        block(
            p,
            "trim",
            v3(s * 0.43, 0.5 * (y[0] + y[1]), 0.5 * (z[0] + z[1])),
            v3(0.05, 0.5 * (y[1] - y[0]), 0.5 * (z[1] - z[0])),
            &[],
        );
    }
}

/// The bars at the sides that keep riders from under the load.
fn side_bars(p: &mut Parts, z: [f32; 2], ys: &[f32], top: f32) {
    sides(|s| {
        for y in ys {
            block(
                p,
                "metal",
                v3(s * 1.21, *y, 0.5 * (z[0] + z[1])),
                v3(0.015, 0.055, 0.5 * (z[1] - z[0])),
                &[],
            );
        }
        let n = ((z[1] - z[0]) / 1.6).ceil().max(1.0) as u32;
        for k in 0..=n {
            let z = z[0] + 0.12 + (z[1] - z[0] - 0.24) * k as f32 / n as f32;
            block(
                p,
                "trim",
                v3(s * 1.17, 0.5 * (ys[0] + top), z),
                v3(0.025, 0.5 * (top - ys[0]) + 0.05, 0.03),
                &[TOP, BOTTOM],
            );
        }
    });
}

/// A tank or an air vessel along the frame, held by two straps.
fn tank(p: &mut Parts, c: Vec3, half: f32, r: f32) {
    let l = |c: Vec3| Lathe::new(c, Vec3::Z, v3(0.38, 0.92, 0.0), 8).squash(1.0, 1.0);
    l(c).draw(
        p,
        &[
            (-half, 0.86 * r, 0.0),
            (-half + 0.03, r, 0.0),
            (half - 0.03, r, 0.0),
            (half, 0.86 * r, 0.0),
        ],
        |_, _| "metal",
        "metal",
    );
    for z in [-0.55 * half, 0.55 * half] {
        let o = l(c + Vec3::Z * z);
        let ring =
            |t: f32| -> Vec<Vec3> { (0..=8).map(|j| o.point(t, r + 0.012, 0.0, j % 8)).collect() };
        sheet(p.slot("trim"), &[ring(-0.03), ring(0.03)], |m| {
            (m - c) * v3(1.0, 1.0, 0.0)
        });
    }
}

/// The rear end at `z` below `parent`: the lamps in their housings at `y`,
/// the plate between them, the bar under it, flaps behind the wheels.
fn rear_end(b: &mut Build, parent: &str, z: f32, y: f32) {
    if !b.far() {
        let p = b.on(parent);
        block(p, "trim", v3(0.0, y, z - 0.05), v3(1.24, 0.045, 0.04), &[]);
        sides(|s| {
            pod_back(p, v3(s * 0.96, y, z - 0.03), v3(0.27, 0.095, 0.05));
            // (Before the lamps, behind the last wheels.)
            block(
                p,
                "trim",
                v3(s * 0.98, 0.40, z - 0.42),
                v3(0.24, 0.24, 0.008),
                &[TOP],
            );
            block(
                p,
                "trim",
                v3(s * 0.62, y - 0.16, z - 0.08),
                v3(0.035, 0.18, 0.03),
                &[TOP],
            );
        });
        // The bar against driving under, striped at its ends.
        let low = y - 0.34;
        block(
            p,
            "metal",
            v3(0.0, low, z - 0.03),
            v3(1.16, 0.055, 0.03),
            &[],
        );
        sides(|s| {
            block(
                p,
                "reflector",
                v3(s * 0.92, low, z + 0.004),
                v3(0.18, 0.035, 0.004),
                &[TOP, BOTTOM, LEFT, RIGHT, FRONT],
            );
        });
        cuboid(p, all("plate"), v3(0.0, y, z + 0.0), v3(0.26, 0.055, 0.006));
    }
    sides(|x| {
        let side = lr(x);
        b.lamp(
            &format!("light_brake_{side}"),
            parent,
            "light_brake",
            v3(x * 1.05, y, z + 0.024),
            v3(0.15, 0.065, 0.006),
            Vec3::Z,
        );
        b.lamp(
            &format!("light_indicator_r{side}"),
            parent,
            "light_indicator",
            v3(x * 0.80, y, z + 0.024),
            v3(0.085, 0.065, 0.006),
            Vec3::Z,
        );
    });
}

/// A lamp's housing: a box with its rear edges cut.
fn pod_back(p: &mut Parts, c: Vec3, half: Vec3) {
    let e = 0.02;
    let ring = |k: f32, z: f32| -> Vec<Vec3> {
        [
            (-1.0f32, -1.0f32),
            (1.0, -1.0),
            (1.0, 1.0),
            (-1.0, 1.0),
            (-1.0, -1.0),
        ]
        .iter()
        .map(|q| c + v3(q.0 * (half.x - k), q.1 * (half.y - k), z))
        .collect()
    };
    let t = p.slot("trim");
    let r = ring(e, half.z);
    poly(t, &r[..4], Vec3::Z);
    sheet(t, &[ring(0.0, -half.z), ring(0.0, half.z - e), r], |m| {
        m - c
    });
}

/// A box body or a curtain-sided one from `z[0]` to `z[1]`: cut edges, a
/// rail along its foot, at the back two doors with their bars and hinges.
fn load(b: &mut Build, parent: &str, z: [f32; 2], y: [f32; 2]) {
    let far = b.far();
    let p = b.on(parent);
    let w = 1.27;
    let mid = v3(0.0, 0.5 * (y[0] + y[1]), 0.5 * (z[0] + z[1]));
    let half = v3(w, 0.5 * (y[1] - y[0]), 0.5 * (z[1] - z[0]));
    block(p, "trim", mid, half, &[TOP, FRONT, REAR, LEFT, RIGHT]);
    if far {
        block(p, "livery", mid, half, &[BOTTOM]);
        return;
    }
    pod(p, "livery", mid - half, mid + half, 0.05);
    for s in [-1.0f32, 1.0] {
        let hidden = if s > 0.0 { LEFT } else { RIGHT };
        block(
            p,
            "metal",
            v3(s * (w + 0.004), y[0] + 0.02, mid.z),
            v3(0.012, 0.06, half.z - 0.03),
            &[hidden],
        );
        // Its side lamps.
        let n = (half.z / 1.3) as u32;
        for k in 0..=n {
            let z = z[0] + 0.5 + (2.0 * half.z - 1.0) * k as f32 / n as f32;
            block(
                p,
                "reflector",
                v3(s * (w + 0.02), y[0] + 0.02, z),
                v3(0.004, 0.022, 0.05),
                &[TOP, BOTTOM, FRONT, REAR, hidden],
            );
        }
    }
    // The rear frame, its doors, bars and hinges.
    let zr = z[1];
    for (c, h) in [
        (v3(0.0, y[1] - 0.09, zr), v3(w - 0.03, 0.055, 0.014)),
        (v3(0.0, y[0] + 0.035, zr), v3(w - 0.03, 0.05, 0.03)),
    ] {
        block(p, "metal", c, h, &[FRONT]);
    }
    let d = [y[0] + 0.10, y[1] - 0.16];
    for s in [-1.0f32, 1.0] {
        let c = v3(s * 0.605, 0.5 * (d[0] + d[1]), zr + 0.004);
        block(
            p,
            "livery",
            c,
            v3(0.598, 0.5 * (d[1] - d[0]), 0.012),
            &[FRONT],
        );
        for x in [0.30, 0.86] {
            let (x, zb) = (s * x, zr + 0.045);
            pipe(
                p,
                "metal",
                &[v3(x, y[0] + 0.03, zb), v3(x, y[1] - 0.07, zb)],
                0.017,
                5,
            );
            for y in [d[0] + 0.12, 0.5 * (d[0] + d[1]), d[1] - 0.12] {
                block(
                    p,
                    "metal",
                    v3(x, y, zr + 0.032),
                    v3(0.045, 0.03, 0.022),
                    &[FRONT],
                );
            }
            // The bar's handle.
            let h = d[0] + 0.42;
            pipe(
                p,
                "metal",
                &[v3(x, h, zb + 0.015), v3(x + s * 0.24, h, zb + 0.015)],
                0.013,
                4,
            );
        }
        for k in 0..4 {
            let y = d[0] + 0.15 + (d[1] - d[0] - 0.3) * k as f32 / 3.0;
            block(
                p,
                "metal",
                v3(s * 1.19, y, zr + 0.022),
                v3(0.06, 0.04, 0.012),
                &[FRONT],
            );
        }
    }
}

pub(super) fn lorry_rigid(b: &mut Build) {
    let far = b.far();
    b.paint("body", 0xD9D9D4);
    b.paint("livery", 0xF2F2EE);
    let (zf, zb) = (-3.8, -1.55);
    lorry_cab(b, zf, zb, 3.05);
    deflector(b, zf + 1.0, zb, 3.05, 0.50);
    load(b, ROOT, [-1.40, 4.4], [1.10, 3.65]);
    let axle = [2.5, LORRY_R, 0.565];
    if far {
        let p = b.root();
        block(p, "trim", v3(0.0, 0.85, 1.4), v3(0.45, 0.17, 2.95), &[TOP]);
        block(p, "metal", v3(0.0, 0.70, 0.2), v3(1.2, 0.22, 1.2), &[TOP]);
    } else {
        let p = b.root();
        beams(p, [zb - 0.3, 4.36], [0.80, 1.06]);
        // Cross beams under the box.
        for k in 0..6 {
            let z = -1.1 + 1.0 * k as f32;
            block(p, "trim", v3(0.0, 1.07, z), v3(1.2, 0.03, 0.04), &[TOP]);
        }
        tank(p, v3(-0.86, 0.70, 0.1), 0.62, 0.27);
        // The batteries' box and the exhaust on the right.
        pod(
            p,
            "trim",
            v3(0.58, 0.46, -0.95),
            v3(1.14, 0.98, -0.25),
            0.03,
        );
        tank(p, v3(0.86, 0.66, 0.55), 0.42, 0.20);
        side_bars(p, [-1.25, 1.72], &[0.50, 0.80], 1.08);
        side_bars(p, [3.28, 4.0], &[0.62, 0.86], 1.08);
        sides(|s| {
            guard(
                p,
                "trim",
                axle,
                [0.1, PI - 0.1],
                [s * 0.70, s * 1.26],
                0.014,
                7,
            );
        });
        rod(p, "trim", v3(-0.8, 0.52, 2.5), v3(0.8, 0.52, 2.5), 0.10, 6);
        rod(
            p,
            "trim",
            v3(-0.9, 0.48, -2.5),
            v3(0.9, 0.48, -2.5),
            0.06,
            4,
        );
    }
    rear_end(b, ROOT, 4.42, 0.90);
    for (s, x) in [(-1.0, "l"), (1.0, "r")] {
        let r = LORRY_R;
        truck_wheel(
            b,
            &format!("wheel_f{x}"),
            ROOT,
            s * 1.24,
            -2.5,
            r,
            0.32,
            Tyres::Steer,
        );
        truck_wheel(
            b,
            &format!("wheel_r{x}"),
            ROOT,
            s * 1.25,
            2.5,
            r,
            0.58,
            Tyres::Twin,
        );
    }
}

pub(super) fn lorry_articulated(b: &mut Build) {
    let far = b.far();
    b.paint("body", 0x2F5D8A);
    b.paint("livery", 0xEDEDE8);
    let (zf, zb, top) = (-3.15, -0.90, 3.25);
    lorry_cab(b, zf, zb, top);
    deflector(b, zf + 0.75, zb, top, 0.68);
    let axle = [1.85, LORRY_R, 0.565];
    // The plates that lead the wind to the trailer.
    sides(|s| {
        let c = [
            v3(s * 1.225, 1.15, zb),
            v3(s * 1.205, 1.15, zb + 0.42),
            v3(s * 1.13, 3.80, zb + 0.42),
            v3(s * 1.13, 3.80, zb),
        ];
        let p = b.root();
        poly(p.slot("body"), &c, Vec3::X * s);
        poly(
            p.slot("trim"),
            &c.map(|v| v - Vec3::X * (0.02 * s)),
            -Vec3::X * s,
        );
    });
    let p = b.root();
    if far {
        block(p, "trim", v3(0.0, 0.85, 0.6), v3(0.5, 0.2, 2.0), &[]);
        block(p, "metal", v3(0.0, 0.70, 0.1), v3(1.18, 0.24, 0.8), &[]);
    } else {
        beams(p, [zb - 0.3, 2.75], [0.78, 1.02]);
        block(p, "trim", v3(0.0, 0.92, 2.72), v3(0.5, 0.10, 0.04), &[]);
        // The plate to stand on, the air lines, the fifth wheel.
        block(p, "metal", v3(0.0, 1.05, -0.35), v3(0.62, 0.02, 0.42), &[]);
        for (k, x) in [-0.16f32, 0.0, 0.16].into_iter().enumerate() {
            let sag = 1.45 - 0.08 * k as f32;
            pipe(
                p,
                ["trim", "reflector", "trim"][k],
                &[
                    v3(x, 2.05, zb),
                    v3(x, 1.80, zb + 0.20),
                    v3(x * 1.3, sag, zb + 0.30),
                    v3(x, 1.62, zb + 0.18),
                    v3(x, 1.55, zb),
                ],
                0.016,
                4,
            );
        }
        let plate: Vec<Vec3> = [
            (-0.45f32, 1.05f32),
            (0.45, 1.05),
            (0.48, 1.70),
            (0.30, 2.20),
            (-0.30, 2.20),
            (-0.48, 1.70),
        ]
        .iter()
        .map(|q| v3(q.0, 1.165, q.1))
        .collect();
        poly(p.slot("metal"), &plate, Vec3::Y);
        block(p, "trim", v3(0.0, 1.09, 1.6), v3(0.42, 0.06, 0.45), &[TOP]);
        sides(|s| {
            tank(p, v3(s * 0.87, 0.69, 0.12), 0.72, 0.29);
            guard(
                p,
                "trim",
                axle,
                [0.05, PI - 0.05],
                [s * 0.69, s * 1.25],
                0.014,
                7,
            );
            block(
                p,
                "trim",
                v3(s * 0.97, 0.45, 2.52),
                v3(0.26, 0.26, 0.008),
                &[],
            );
        });
        rod(
            p,
            "trim",
            v3(-0.8, 0.52, 1.85),
            v3(0.8, 0.52, 1.85),
            0.11,
            6,
        );
        rod(
            p,
            "trim",
            v3(-0.9, 0.48, -1.85),
            v3(0.9, 0.48, -1.85),
            0.06,
            4,
        );
    }
    for (s, x) in [(-1.0, "l"), (1.0, "r")] {
        let r = LORRY_R;
        truck_wheel(
            b,
            &format!("wheel_f{x}"),
            ROOT,
            s * 1.24,
            -1.85,
            r,
            0.32,
            Tyres::Steer,
        );
        truck_wheel(
            b,
            &format!("wheel_r{x}"),
            ROOT,
            s * 1.25,
            1.85,
            r,
            0.58,
            Tyres::Twin,
        );
    }
    semi_trailer(b);
}

/// The semi-trailer: it turns about its kingpin over the fifth wheel.
fn semi_trailer(b: &mut Build) {
    let far = b.far();
    if !far {
        b.node("trailer", ROOT, v3(0.0, 1.25, 1.6));
    }
    load(b, "trailer", [0.0, 13.6], [1.30, 4.0]);
    let axles = [10.0f32, 11.3, 12.6];
    let p = b.on("trailer");
    if far {
        block(p, "trim", v3(0.0, 1.1, 8.4), v3(0.5, 0.2, 5.2), &[TOP]);
        block(p, "metal", v3(0.0, 0.8, 6.4), v3(1.2, 0.2, 2.6), &[TOP]);
    } else {
        block(p, "trim", v3(0.0, 1.24, 1.6), v3(0.55, 0.06, 1.3), &[TOP]);
        beams(p, [2.9, 13.5], [0.92, 1.30]);
        for k in 0..9 {
            let z = 3.2 + 1.2 * k as f32;
            block(p, "trim", v3(0.0, 1.25, z), v3(1.2, 0.04, 0.05), &[TOP]);
        }
        // The legs it stands on alone, their gear and feet.
        sides(|s| {
            block(
                p,
                "trim",
                v3(s * 0.88, 1.0, 3.6),
                v3(0.075, 0.30, 0.075),
                &[TOP],
            );
            block(
                p,
                "metal",
                v3(s * 0.88, 0.55, 3.6),
                v3(0.055, 0.17, 0.055),
                &[TOP],
            );
            block(
                p,
                "trim",
                v3(s * 0.88, 0.36, 3.6),
                v3(0.14, 0.025, 0.12),
                &[],
            );
        });
        pipe(
            p,
            "trim",
            &[v3(-0.88, 1.0, 3.6), v3(0.88, 1.0, 3.6)],
            0.03,
            4,
        );
        side_bars(p, [4.2, 9.3], &[0.58, 0.88], 1.28);
        // The box for the pallets behind the bars.
        block(p, "trim", v3(0.0, 0.86, 8.2), v3(1.05, 0.22, 0.75), &[TOP]);
        for z in axles {
            sides(|s| {
                guard(
                    p,
                    "trim",
                    [z, 0.5, 0.545],
                    [0.35, PI - 0.35],
                    [s * 0.86, s * 1.26],
                    0.014,
                    4,
                );
            });
            rod(p, "trim", v3(-0.95, 0.5, z), v3(0.95, 0.5, z), 0.075, 6);
        }
    }
    rear_end(b, "trailer", 13.62, 1.02);
    for (k, z) in axles.into_iter().enumerate() {
        sides(|s| {
            let name = format!("wheel_r{}_{}", k + 2, lr(s));
            truck_wheel(b, &name, "trailer", s * 1.25, z, 0.5, 0.38, Tyres::Trailer);
        });
    }
}

// ---------------------------------------------------------------------
// The farm tractor.

/// The cab's half width by the height.
const TRACTOR_CAB: [(f32, f32); 4] = [(1.05, 0.56), (1.72, 0.74), (2.60, 0.68), (3.0, 0.68)];
/// The bonnet: z, its foot, its top, its half width.
const BONNET: [[f32; 4]; 5] = [
    [-2.24, 0.86, 1.30, 0.27],
    [-2.16, 0.78, 1.40, 0.33],
    [-1.80, 0.74, 1.49, 0.375],
    [-1.05, 0.74, 1.58, 0.41],
    [-0.24, 0.74, 1.64, 0.43],
];

pub(super) fn tractor(b: &mut Build) {
    let far = b.far();
    b.paint("body", 0x3F6E8C);
    b.paint("rim", 0xD6D3C8);
    b.paint("light_glow", 0xF08A10);
    let (rf, rr) = (0.56, 0.84);
    bonnet(b);
    tractor_cab(b);
    // The mudguards over the rear wheels, with a lip down the outside.
    let p = b.root();
    sides(|s| {
        let steps = if far { 4 } else { 9 };
        let wheel = [1.2, rr, rr + 0.075];
        let (a, x) = ([0.28, PI - 0.30], [s * 0.62, s * 1.20]);
        if far {
            guard(p, "body", wheel, a, x, 0.05, steps);
            return;
        }
        guard(p, "body", wheel, a, x, 0.02, steps);
        guard(
            p,
            "body",
            [1.2, rr, rr + 0.02],
            a,
            [s * 1.18, s * 1.215],
            0.075,
            steps,
        );
        guard(
            p,
            "trim",
            [1.2, rr, rr + 0.015],
            a,
            [s * 1.212, s * 1.225],
            0.02,
            steps,
        );
        guard(
            p,
            "trim",
            [-1.2, rf, rf + 0.06],
            [0.35, PI - 0.75],
            [s * 0.60, s * 0.99],
            0.018,
            6,
        );
        pipe(
            p,
            "trim",
            &[
                v3(s * 0.30, 0.86, -1.1),
                v3(s * 0.56, 1.0, -1.16),
                v3(s * 0.70, 1.17, -1.2),
            ],
            0.022,
            4,
        );
        // Steps up to the door, the tank before them.
        for (k, y) in [0.44f32, 0.70, 0.96].into_iter().enumerate() {
            let x = s * (0.86 - 0.07 * k as f32);
            block(p, "metal", v3(x, y, 0.02), v3(0.14, 0.015, 0.17), &[]);
        }
        for z in [-0.15, 0.19] {
            block(p, "trim", v3(s * 0.80, 0.72, z), v3(0.10, 0.30, 0.012), &[]);
        }
        pod(
            p,
            "trim",
            v3((s * 0.66 - 0.18).min(s * 0.66 + 0.18), 0.52, -0.62),
            v3((s * 0.66 - 0.18).max(s * 0.66 + 0.18), 1.02, -0.20),
            0.05,
        );
    });
    if far {
        block(p, "trim", v3(0.0, 0.80, 0.2), v3(0.40, 0.26, 1.6), &[TOP]);
        block(
            p,
            "trim",
            v3(0.0, 0.66, -2.36),
            v3(0.36, 0.16, 0.14),
            &[REAR],
        );
    } else {
        tractor_details(b);
    }
    sides(|s| {
        let side = lr(s);
        lugged_wheel(
            b,
            &format!("wheel_f{side}"),
            v3(s * 0.80, rf, -1.2),
            rf,
            0.34,
            20,
            13,
        );
        lugged_wheel(
            b,
            &format!("wheel_r{side}"),
            v3(s * 0.96, rr, 1.2),
            rr,
            0.48,
            24,
            15,
        );
        b.lamp(
            &format!("light_head_{side}"),
            ROOT,
            "light_head",
            v3(s * 0.165, 1.20, -2.262),
            v3(0.075, 0.05, 0.012),
            -Vec3::Z,
        );
        b.lamp(
            &format!("light_indicator_f{side}"),
            ROOT,
            "light_indicator",
            v3(s * 0.79, 2.52, -0.21),
            v3(0.035, 0.06, 0.03),
            -Vec3::Z,
        );
        b.lamp(
            &format!("light_brake_{side}"),
            ROOT,
            "light_brake",
            v3(s * 1.05, 1.38, 2.055),
            v3(0.085, 0.055, 0.014),
            Vec3::Z,
        );
        b.lamp(
            &format!("light_indicator_r{side}"),
            ROOT,
            "light_indicator",
            v3(s * 0.86, 1.38, 2.055),
            v3(0.075, 0.055, 0.014),
            Vec3::Z,
        );
    });
    // The beacon on the roof.
    let at = v3(-0.48, 2.94, 1.05);
    let p = b.part("light_beacon", ROOT, at);
    if far {
        block(p, "light_glow", at, v3(0.05, 0.07, 0.05), &[BOTTOM]);
    } else {
        Lathe::new(at - Vec3::Y * 0.05, Vec3::Y, Vec3::Z, 10).draw(
            p,
            &[
                (0.0, 0.06, 0.0),
                (0.09, 0.055, 0.0),
                (0.125, 0.032, 0.0),
                (0.13, 0.0, 0.0),
            ],
            |_, _| "light_glow",
            "light_glow",
        );
    }
}

fn bonnet(b: &mut Build) {
    let far = b.far();
    let ring = |[z, y0, y1, w]: [f32; 4]| -> Vec<Vec3> {
        let half: Vec<(f32, f32)> = if far {
            vec![(w, y0), (w, y1 - 0.10), (w - 0.10, y1)]
        } else {
            vec![
                (w * 0.96, y0),
                (w, y0 + 0.22),
                (w, y1 - 0.15),
                (w - 0.035, y1 - 0.065),
                (w - 0.11, y1 - 0.018),
                (0.4 * w, y1),
            ]
        };
        half.iter()
            .map(|q| v3(q.0, q.1, z))
            .chain(half.iter().rev().map(|q| v3(-q.0, q.1, z)))
            .collect()
    };
    let secs: Vec<Vec<Vec3>> = BONNET
        .iter()
        .enumerate()
        .filter(|(k, _)| !far || k % 2 == 0)
        .map(|(_, s)| ring(*s))
        .collect();
    let p = b.root();
    sheet(p.slot("body"), &secs, |m| v3(m.x, m.y - 1.1, 0.0));
    let nose = &secs[0];
    poly(p.slot("body"), nose, -Vec3::Z);
    // The grille in the nose.
    let z = BONNET[0][0];
    let g = |x: f32, y: f32, z: f32| v3(x, y, z);
    let field =
        |x: f32, y0: f32, y1: f32, z: f32| [g(-x, y0, z), g(x, y0, z), g(x, y1, z), g(-x, y1, z)];
    poly(
        p.slot("trim"),
        &field(0.245, 0.88, 1.265, z - 0.006),
        -Vec3::Z,
    );
    if far {
        return;
    }
    for k in 0..4 {
        let y = 0.92 + 0.055 * k as f32;
        block(
            p,
            "trim",
            v3(0.0, y, z - 0.012),
            v3(0.225, 0.014, 0.012),
            &[REAR],
        );
    }
    block(
        p,
        "metal",
        v3(0.0, 1.20, z - 0.012),
        v3(0.05, 0.02, 0.008),
        &[REAR],
    );
}

/// The glass cab on its floor: black posts, a roof in the tractor's colour.
fn tractor_cab(b: &mut Build) {
    let far = b.far();
    let w = |y: f32| at(&TRACTOR_CAB, y);
    // The windscreen and the rear window lean in a little.
    let zf = |y: f32| -0.26 + 0.07 * (y - 1.05) / 1.55;
    let zr = |y: f32| 1.36 - 0.05 * (y - 1.05) / 1.55;
    let ys = [1.05, 1.72, 2.60];
    let p = b.root();
    let g = p.slot("glass");
    for y in ys.windows(2) {
        for (z, out) in [
            (&zf as &dyn Fn(f32) -> f32, -Vec3::Z),
            (&zr as &dyn Fn(f32) -> f32, Vec3::Z),
        ] {
            let q = [
                v3(-w(y[0]), y[0], z(y[0])),
                v3(w(y[0]), y[0], z(y[0])),
                v3(w(y[1]), y[1], z(y[1])),
                v3(-w(y[1]), y[1], z(y[1])),
            ];
            poly(g, &q, out);
        }
        for s in [-1.0f32, 1.0] {
            let q = [
                v3(s * w(y[0]), y[0], zf(y[0])),
                v3(s * w(y[0]), y[0], zr(y[0])),
                v3(s * w(y[1]), y[1], zr(y[1])),
                v3(s * w(y[1]), y[1], zf(y[1])),
            ];
            poly(g, &q, Vec3::X * s);
        }
    }
    // The roof, its edge over the glass, a hatch.
    let roof = |y: f32, e: f32| -> Vec<Vec3> {
        let (x, z0, z1, c) = (0.80 - e, -0.40 + e, 1.52 - e, 0.12);
        [
            (-x + c, z0),
            (x - c, z0),
            (x, z0 + c),
            (x, z1 - c),
            (x - c, z1),
            (-x + c, z1),
            (-x, z1 - c),
            (-x, z0 + c),
            (-x + c, z0),
        ]
        .iter()
        .map(|q| v3(q.0, y, q.1))
        .collect()
    };
    let mid = v3(0.0, 2.6, 0.56);
    let rows = if far {
        vec![roof(2.60, 0.06), roof(2.74, 0.0), roof(2.86, 0.16)]
    } else {
        vec![
            roof(2.60, 0.06),
            roof(2.64, 0.0),
            roof(2.76, 0.0),
            roof(2.82, 0.05),
            roof(2.865, 0.20),
        ]
    };
    let s = p.slot("body");
    sheet(s, &rows, |m| m - mid);
    poly(s, &rows[rows.len() - 1][..8], Vec3::Y);
    poly(p.slot("trim"), &rows[0][..8], -Vec3::Y);
    // The floor and what is under it.
    block(
        p,
        "trim",
        v3(0.0, 1.0, 0.55),
        v3(0.60, 0.075, 0.86),
        if far { &[TOP] } else { &[] },
    );
    let r = 0.032;
    sides(|s| {
        let post = |z: &dyn Fn(f32) -> f32| -> Vec<Vec3> {
            ys.iter().map(|y| v3(s * w(*y), *y, z(*y))).collect()
        };
        let sides = if far { 3 } else { 6 };
        pipe(p, "trim", &post(&zf), r, sides);
        pipe(p, "trim", &post(&zr), r, sides);
        pipe(
            p,
            "trim",
            &post(&|_| 0.50),
            0.75 * r,
            if far { 3 } else { 4 },
        );
        if far {
            return;
        }
        // The door's handle, the mirrors on their arms.
        block(
            p,
            "metal",
            v3(s * 0.755, 1.62, 0.40),
            v3(0.02, 0.018, 0.07),
            &[],
        );
        pipe(
            p,
            "trim",
            &[
                v3(s * 0.69, 2.50, -0.20),
                v3(s * 0.94, 2.46, -0.28),
                v3(s * 0.98, 2.36, -0.28),
            ],
            0.016,
            4,
        );
        mirror(p, v3(s * 0.98, 2.20, -0.28), v3(0.085, 0.16, 0.03));
        // Working lamps under the roof's edge.
        for (x, z, hidden) in [(0.42, -0.385, REAR), (0.42, 1.505, FRONT)] {
            block(
                p,
                "metal",
                v3(s * x, 2.70, z),
                v3(0.075, 0.045, 0.03),
                &[hidden],
            );
        }
    });
}

fn tractor_details(b: &mut Build) {
    let p = b.root();
    // The engine and the gearbox, the axles.
    block(
        p,
        "trim",
        v3(0.0, 0.66, -1.15),
        v3(0.24, 0.18, 0.95),
        &[TOP],
    );
    block(p, "trim", v3(0.0, 0.76, 0.55), v3(0.32, 0.24, 1.05), &[TOP]);
    rod(
        p,
        "trim",
        v3(-0.68, 0.56, -1.2),
        v3(0.68, 0.56, -1.2),
        0.085,
        6,
    );
    rod(
        p,
        "trim",
        v3(-0.80, 0.84, 1.2),
        v3(0.80, 0.84, 1.2),
        0.15,
        8,
    );
    // Weights side by side on their carrier.
    block(p, "trim", v3(0.0, 0.70, -2.16), v3(0.24, 0.10, 0.12), &[]);
    for k in 0..8 {
        let x = -0.3325 + 0.095 * k as f32;
        let c = v3(x, 0.66, -2.36);
        let h = v3(0.041, 0.17, 0.125);
        let ring = |dx: f32| -> Vec<Vec3> {
            [
                (-0.7f32, -1.0f32),
                (1.0, -1.0),
                (1.0, 1.0),
                (-0.6, 1.0),
                (-1.0, 0.6),
                (-1.0, -0.5),
                (-0.7, -1.0),
            ]
            .iter()
            .map(|q| c + v3(dx, q.1 * h.y, q.0 * h.z))
            .collect()
        };
        let s = p.slot("trim");
        let (l, r) = (ring(-h.x), ring(h.x));
        poly(s, &l[..6], -Vec3::X);
        poly(s, &r[..6], Vec3::X);
        sheet(s, &[l, r], |m| (m - c) * v3(0.0, 1.0, 1.0));
    }
    // The exhaust up the right front post.
    let (x, z) = (0.56, -0.40);
    pipe(
        p,
        "trim",
        &[v3(0.36, 1.30, z), v3(x, 1.38, z), v3(x, 1.55, z)],
        0.04,
        8,
    );
    Lathe::new(v3(x, 1.52, z), Vec3::Y, Vec3::Z, 10).draw(
        p,
        &[
            (0.0, 0.04, 0.0),
            (0.04, 0.075, 0.0),
            (0.62, 0.075, 0.0),
            (0.68, 0.036, 0.0),
        ],
        |_, _| "metal",
        "metal",
    );
    pipe(
        p,
        "metal",
        &[
            v3(x, 2.18, z),
            v3(x, 2.80, z),
            v3(x, 2.92, z + 0.05),
            v3(x, 2.97, z + 0.14),
        ],
        0.034,
        8,
    );
    // The three-point linkage, the hitch, the shaft's guard, the plate.
    sides(|s| {
        pipe(
            p,
            "trim",
            &[
                v3(s * 0.24, 0.62, 1.50),
                v3(s * 0.40, 0.56, 1.95),
                v3(s * 0.42, 0.52, 2.16),
            ],
            0.034,
            5,
        );
        pipe(
            p,
            "trim",
            &[v3(s * 0.38, 0.58, 1.86), v3(s * 0.30, 1.14, 1.62)],
            0.022,
            4,
        );
        pipe(
            p,
            "trim",
            &[v3(s * 0.10, 1.10, 1.50), v3(s * 0.30, 1.14, 1.62)],
            0.03,
            4,
        );
        // What the lamps stand on.
        block(
            p,
            "trim",
            v3(s * 0.96, 1.38, 2.02),
            v3(0.20, 0.07, 0.025),
            &[],
        );
    });
    pipe(
        p,
        "metal",
        &[v3(0.0, 0.98, 1.50), v3(0.0, 0.92, 2.08)],
        0.026,
        6,
    );
    block(p, "trim", v3(0.0, 0.56, 1.70), v3(0.09, 0.05, 0.16), &[]);
    block(p, "trim", v3(0.0, 0.84, 1.68), v3(0.10, 0.08, 0.10), &[]);
    cuboid(p, all("plate"), v3(0.0, 1.38, 1.47), v3(0.26, 0.055, 0.006));
    block(p, "trim", v3(0.0, 1.38, 1.44), v3(0.28, 0.07, 0.02), &[]);
}

#[cfg(test)]
mod tests {
    use crate::model::{Model, is_far_level};
    use crate::vehicles::Vehicle;
    use glam::{Affine3A, Vec3};

    const HEAVY: [Vehicle; 4] = [
        Vehicle::BusCity,
        Vehicle::LorryRigid,
        Vehicle::LorryArticulated,
        Vehicle::TractorFarm,
    ];

    /// The corners of the near model's triangles below the nodes `keep`
    /// takes, with their slots.
    fn corners(m: &Model, keep: impl Fn(usize) -> bool) -> Vec<(Vec3, String)> {
        let mut out = Vec::new();
        for (i, n) in m.nodes.iter().enumerate() {
            if !keep(i) || m.under_named(i, is_far_level) {
                continue;
            }
            let w = m.world(i);
            for p in &n.primitives {
                for q in &p.positions {
                    let slot = m.materials[p.material].name.clone();
                    out.push((w.transform_point3(Vec3::from(*q)), slot));
                }
            }
        }
        out
    }

    /// Both sides alike: the wheels mirror each other, all of them stand on
    /// the ground, and the body is no wider on one side.
    #[test]
    fn the_wheels_stand_in_pairs_on_the_ground() {
        for v in HEAVY {
            let m = v.model();
            let mut wheels = 0;
            for (i, n) in m.nodes.iter().enumerate() {
                if !n.name.starts_with("wheel_") || m.under_named(i, is_far_level) {
                    continue;
                }
                wheels += 1;
                let (lo, hi) = m.bounds_where(|k| k == i).unwrap();
                assert!(lo.y.abs() < 0.02, "{v:?} {}: {lo}", n.name);
                let mirror = m.nodes.iter().enumerate().any(|(k, o)| {
                    o.name.starts_with("wheel_")
                        && !m.under_named(k, is_far_level)
                        && m.bounds_where(|q| q == k).is_some_and(|(a, b)| {
                            (a.x + hi.x).abs() < 0.02
                                && (b.x + lo.x).abs() < 0.02
                                && (a.z - lo.z).abs() < 0.02
                        })
                });
                assert!(mirror, "{v:?} {}", n.name);
            }
            assert!(wheels >= 4, "{v:?}");
            let paint = |s: &str| ["body", "livery", "cargo", "glass"].contains(&s);
            let xs = corners(&m, |_| true);
            let xs = xs.iter().filter(|(_, s)| paint(s)).map(|(p, _)| p.x);
            let (lo, hi) = xs.fold((0f32, 0f32), |(a, b), x| (a.min(x), b.max(x)));
            assert!((lo + hi).abs() < 0.03, "{v:?}: {lo} .. {hi}");
        }
    }

    /// Lorries drive on twin rear tyres: twice the front's width.
    #[test]
    fn the_driven_axle_has_twin_tyres() {
        for v in [
            Vehicle::LorryRigid,
            Vehicle::LorryArticulated,
            Vehicle::BusCity,
        ] {
            let m = v.model();
            let width = |name: &str| {
                let w = m.node(name).unwrap();
                let (lo, hi) = m.bounds_where(|k| k == w).unwrap();
                hi.x - lo.x
            };
            assert!(
                width("wheel_rl") > 1.6 * width("wheel_fl"),
                "{v:?}: {} / {}",
                width("wheel_rl"),
                width("wheel_fl")
            );
        }
    }

    /// The trailer turns about its kingpin without touching the cab, its
    /// deflectors or the chassis: up to 50° either way.
    #[test]
    fn the_trailer_clears_the_cab_when_it_turns() {
        let m = Vehicle::LorryArticulated.model();
        let t = m.node("trailer").unwrap();
        let king = Vec3::from(m.world(t).translation);
        let load = corners(&m, |i| m.is_below(i, t));
        let load = load.iter().filter(|(_, s)| s == "cargo").map(|(p, _)| *p);
        let (lo, hi) = load.fold((Vec3::MAX, Vec3::MIN), |(a, b), p| (a.min(p), b.max(p)));
        let own = corners(&m, |i| !m.is_below(i, t));
        for deg in (-50..=50).step_by(5) {
            let turn = Affine3A::from_translation(king)
                * Affine3A::from_rotation_y((deg as f32).to_radians())
                * Affine3A::from_translation(-king);
            let back = turn.inverse();
            for (p, slot) in &own {
                let q = back.transform_point3(*p);
                let inside = q.cmpgt(lo + 0.01).all() && q.cmplt(hi - 0.01).all();
                assert!(!inside, "{slot} at {p} in the trailer turned {deg}°");
            }
        }
    }

    /// A bus's door leaves stand back from its side, and the kerb side only.
    #[test]
    fn the_doors_are_set_back() {
        let m = Vehicle::BusCity.model();
        let (lo, hi) = m.near_bounds().unwrap();
        let doors: Vec<usize> = (0..m.nodes.len())
            .filter(|&i| m.nodes[i].name.starts_with("door_") && !m.under_named(i, is_far_level))
            .collect();
        assert_eq!(doors.len(), 2);
        let body = corners(&m, |i| !doors.contains(&i));
        for &d in &doors {
            let (a, b) = m.bounds_where(|k| k == d).unwrap();
            let kerb = a.x.abs().max(b.x.abs());
            let side = body
                .iter()
                .filter(|(p, s)| s == "livery" && p.x * (a.x + b.x) > 0.0 && p.y < 1.3)
                .map(|(p, _)| p.x.abs())
                .fold(0.0, f32::max);
            assert!(kerb < side - 0.005, "{kerb} / {side}");
            assert!(a.y < 0.4 && b.y > 2.3, "a low floor: {a} {b}");
            assert!(a.z > lo.z && b.z < hi.z);
        }
    }

    /// What the brief names is there: signs, beacon, lugs, weights.
    #[test]
    fn the_signs_and_the_beacon_are_there() {
        let bus = Vehicle::BusCity.model();
        let signs = corners(&bus, |_| true);
        let signs: Vec<_> = signs.iter().filter(|(_, s)| s == "display").collect();
        assert!(!signs.is_empty());
        assert!(signs.iter().all(|(p, _)| p.y > 2.2), "over the windows");
        let t = Vehicle::TractorFarm.model();
        let b = t.node("light_beacon").unwrap();
        let (lo, _) = t.bounds_where(|k| k == b).unwrap();
        assert!(lo.y > 2.7, "on the roof: {lo}");
        // The rear wheels are the big ones.
        let r = |n: &str| {
            let (lo, hi) = t.bounds_where(|k| k == t.node(n).unwrap()).unwrap();
            hi.y - lo.y
        };
        assert!(r("wheel_rl") > 1.4 * r("wheel_fl"));
    }
}
