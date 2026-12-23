//! A ray through the light's geometry: what it hits, how far away, the
//! surface's normal and colour, and how much light the crowns on its way
//! let through. No memory is allocated and nothing is looked up by name:
//! this is the inner loop of the light grid.
//!
//! A ray walks square by square (near blocks where they are, far tiles
//! elsewhere), in a square over the 8 × 8-cell fields whose highest thing
//! it passes above, and in the rest cell by cell.

use glam::Vec3;

use super::columns::{
    CELLS, CORNERS, CROWN_STEPS, Columns, DENSITY_STEPS, GroundKind, MAX_CHAIN, SKIP, SKIPS, Solid,
    SolidKind,
};
use super::map::LightMap;
use super::weather::linear;

/// What a ray hit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HitKind {
    /// Land.
    Ground,
    Road,
    Water,
    /// An upright face: a house's wall, a pier, a deck's side, a tunnel's
    /// lining.
    Wall,
    /// A roof or a deck from above.
    Roof,
    /// A deck or a tunnel's ceiling from below.
    Under,
    /// A crown (only with [`Crowns::Stop`]).
    Crown,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hit {
    /// Distance from the ray's start (m; the direction has length 1).
    pub t: f32,
    pub kind: HitKind,
    /// Of the surface, towards the ray's side.
    pub normal: Vec3,
    /// Reflectance as sRGB bytes, dry and without snow
    /// ([`super::weather::SurfaceWeather::reflectance`] adds those).
    pub colour: [u8; 3],
}

/// What the ray does in the crowns.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Crowns {
    /// Goes on, weakened ([`Seen::through`]), and keeps the crowns' mean
    /// distance and colour.
    Thin,
    /// Goes on, weakened; no distance and colour (shadow rays).
    Shade,
    /// Ends in them at this optical depth (a random one for a path).
    Stop(f32),
}

/// What a ray met.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Seen {
    /// The first solid thing (or crown, [`Crowns::Stop`]); `None`: the sky,
    /// or `max` reached.
    pub hit: Option<Hit>,
    /// The share of the light the crowns up to there let through (1 – 0).
    pub through: f32,
    /// Where the light the crowns take is taken, on average (m;
    /// [`Crowns::Thin`], if `through` < 1).
    pub crown_t: f32,
    /// The mean colour of those crowns (linear).
    pub crown_colour: [f32; 3],
}

/// Shadow rays through crowns this deep (0.4 % of the light left) are dark.
const DARK: f32 = 5.5;
/// Steps up to this many cells high between roof cells are the slope of a
/// roof, not a wall.
const ROOF_STEP_CELLS: f32 = 2.5;
/// A ray that starts at most this far (m) over a roof starts on it.
const ON_ROOF_M: f32 = 0.1;

/// The state of a ray on its way.
struct March {
    o: Vec3,
    d: Vec3,
    inv: Vec3,
    crowns: Crowns,
    tau: f32,
    through: f32,
    sum_t: f32,
    sum_c: [f32; 3],
    /// The void the ray is in, with its square's number of the solid.
    void: Option<Solid>,
    /// Top of the building in the cell before.
    roof: f32,
    /// The ray started on this roof and has not left it yet: its steps are
    /// a slope, so a ray steeper than the steps goes through them.
    climbs: bool,
    /// The face the ray came in through: 0 none (the start), 1 along x,
    /// 2 along z.
    face: u8,
    hit: Option<Hit>,
}

impl LightMap {
    /// Follows a ray from `o` (map metres) along `d` (length 1) for at most
    /// `max` metres.
    pub fn trace(&self, o: Vec3, d: Vec3, max: f32, crowns: Crowns) -> Seen {
        // No zero components: every division below is finite.
        let nudge = |v: f32| {
            if v.abs() < 1e-7 {
                1e-7f32.copysign(v)
            } else {
                v
            }
        };
        let d = Vec3::new(nudge(d.x), nudge(d.y), nudge(d.z));
        let mut m = March {
            o,
            d,
            inv: d.recip(),
            crowns,
            tau: 0.0,
            through: 1.0,
            sum_t: 0.0,
            sum_c: [0.0; 3],
            void: None,
            roof: f32::NEG_INFINITY,
            climbs: false,
            face: 0,
            hit: None,
        };
        self.walk(&mut m, max);
        if crowns == Crowns::Shade {
            m.through = (-m.tau).exp();
        }
        let seen = 1.0 - m.through;
        let mean = if seen > 1e-6 { 1.0 / seen } else { 0.0 };
        Seen {
            hit: m.hit,
            through: m.through,
            crown_t: m.sum_t * mean,
            crown_colour: m.sum_c.map(|c| c * mean),
        }
    }

    /// How much of the light from direction `d` reaches `o` (0: a solid
    /// thing is in between).
    pub fn light_through(&self, o: Vec3, d: Vec3, max: f32) -> f32 {
        let s = self.trace(o, d, max, Crowns::Shade);
        if s.hit.is_some() { 0.0 } else { s.through }
    }

    fn walk(&self, m: &mut March, max: f32) {
        let (far0, far1) = self.far.bounds();
        let (near0, near1) = self.near.bounds();
        // When the ray is over the near window.
        let span = |lo: [f32; 2], hi: [f32; 2]| {
            let (a, b) = ((lo[0] - m.o.x) * m.inv.x, (hi[0] - m.o.x) * m.inv.x);
            let (c, e) = ((lo[1] - m.o.z) * m.inv.z, (hi[1] - m.o.z) * m.inv.z);
            (a.min(b).max(c.min(e)), a.max(b).min(c.max(e)))
        };
        let (n0, n1) = span(near0, near1);
        let (f0, f1) = span(far0, far1);
        let end = max.min(f1.max(n1));
        let mut t = 0.0f32.max(f0.min(n0));
        while t < end {
            if m.d.y > 0.0 && m.o.y + m.d.y * t > self.top {
                return;
            }
            // A little ahead, so a ray on a border is in the square it
            // goes into.
            let ahead = t + 1e-3;
            let (x, z) = (m.o.x + m.d.x * ahead, m.o.z + m.d.z * ahead);
            let near = ahead >= n0 && ahead < n1;
            let mut limit = end;
            let mut found = None;
            if near {
                let w = &self.near;
                let (i, k) = (
                    (x * w.inv_side).floor() as i32,
                    (z * w.inv_side).floor() as i32,
                );
                let (sx, sz) = (i as f32 * w.side, k as f32 * w.side);
                limit = limit.min(m.leaves(sx, sz, w.side));
                found = w.get(i, k).map(|c| (c, sx, sz));
            } else if ahead < n0 {
                limit = limit.min(n0);
            }
            if found.is_none() {
                let w = &self.far;
                let (i, k) = (
                    (x * w.inv_side).floor() as i32,
                    (z * w.inv_side).floor() as i32,
                );
                let (sx, sz) = (i as f32 * w.side, k as f32 * w.side);
                limit = limit.min(m.leaves(sx, sz, w.side));
                found = w.get(i, k).map(|c| (c, sx, sz));
            }
            let limit = limit.max(ahead);
            if let Some((c, sx, sz)) = found
                && m.square(c, sx, sz, t, limit)
            {
                return;
            }
            t = limit;
        }
    }

    /// Whether `p` is inside something solid (a light probe there is
    /// dark).
    pub fn inside(&self, p: Vec3) -> bool {
        let Some((c, x, z)) = self.at(p.x, p.z) else {
            return false;
        };
        let cell = |v: f32| ((v / c.cell_m) as usize).min(CELLS - 1);
        let mut list = [Solid::default(); MAX_CHAIN];
        let n = c.chain(cell(z) * CELLS + cell(x), &mut list);
        solid_at(&list[..n], p.y, c.height(x, z)).is_some()
    }
}

/// What is solid at height `y` of a column: the number of the solid, or
/// [`GROUND`].
fn solid_at(list: &[Solid], y: f32, ground: f32) -> Option<usize> {
    let mut open = false;
    let mut found = None;
    for (i, s) in list.iter().enumerate() {
        match s.kind {
            SolidKind::Void => open |= y > s.lo && y < s.hi,
            SolidKind::Slab if y > s.lo && y < s.hi => return Some(i),
            SolidKind::Block if y < s.hi && found.is_none() => found = Some(i),
            _ => {}
        }
    }
    if open {
        return None;
    }
    found.or((y < ground).then_some(GROUND))
}

const GROUND: usize = usize::MAX;

impl Columns {
    /// The solids of cell `at` into `list`; how many.
    #[inline]
    fn chain(&self, at: usize, list: &mut [Solid; MAX_CHAIN]) -> usize {
        let mut s = self.solid.get(at).copied().unwrap_or(0);
        let mut n = 0;
        while s != 0 && n < MAX_CHAIN {
            list[n] = self.solids[usize::from(s)];
            s = list[n].next;
            n += 1;
        }
        n
    }
}

fn floor_kind(k: Option<GroundKind>) -> HitKind {
    match k {
        None => HitKind::Roof,
        Some(GroundKind::Land) => HitKind::Ground,
        Some(GroundKind::Road) => HitKind::Road,
        Some(GroundKind::Water) => HitKind::Water,
    }
}

/// The ground of one cell under a ray, over the ray's distance `t`.
struct GroundUnder {
    /// Corner heights: here, one on along x, along z, both.
    h: [f32; 4],
    /// The ray in the cell's coordinates (0 – 1) at t = 0, and per metre.
    a: f32,
    b: f32,
    da: f32,
    db: f32,
}

impl GroundUnder {
    /// The ground's height under the ray at `t`, on triangle `far` (the one
    /// away from the cell's first corner).
    #[inline(always)]
    fn on(&self, far: bool, t: f32) -> f32 {
        let (a, b) = (self.a + self.da * t, self.b + self.db * t);
        let [h00, h10, h01, h11] = self.h;
        if far {
            h11 + (1.0 - a) * (h01 - h11) + (1.0 - b) * (h10 - h11)
        } else {
            h00 + a * (h10 - h00) + b * (h01 - h00)
        }
    }

    /// Which triangle the ray is over at `t`.
    #[inline(always)]
    fn far(&self, t: f32) -> bool {
        self.a + self.b + (self.da + self.db) * t > 1.0
    }

    fn normal(&self, far: bool, cell_m: f32) -> Vec3 {
        let [h00, h10, h01, h11] = self.h;
        let (gx, gz) = if far {
            (h11 - h01, h11 - h10)
        } else {
            (h10 - h00, h01 - h00)
        };
        Vec3::new(-gx, cell_m, -gz).normalize()
    }

    /// When the ray crosses the cell's diagonal, if between `t0` and `t1`.
    #[inline(always)]
    fn diagonal(&self, t0: f32, t1: f32) -> Option<f32> {
        let s = self.da + self.db;
        if s.abs() < 1e-9 {
            return None;
        }
        let t = (1.0 - self.a - self.b) / s;
        (t > t0 && t < t1).then_some(t)
    }
}

impl March {
    #[inline(always)]
    fn y(&self, t: f32) -> f32 {
        self.o.y + self.d.y * t
    }

    /// When the ray leaves the square from (sx, sz).
    #[inline(always)]
    fn leaves(&self, sx: f32, sz: f32, side: f32) -> f32 {
        let x = if self.d.x > 0.0 { sx + side } else { sx };
        let z = if self.d.z > 0.0 { sz + side } else { sz };
        ((x - self.o.x) * self.inv.x).min((z - self.o.z) * self.inv.z)
    }

    /// Through the columns `c` whose corner is at (sx, sz), from `t0` to
    /// `t1`; true: the ray ends here.
    fn square(&mut self, c: &Columns, sx: f32, sz: f32, t0: f32, t1: f32) -> bool {
        if self.y(t0).min(self.y(t1)) > c.top {
            return false;
        }
        let ic = 1.0 / c.cell_m;
        let (uo, vo) = ((self.o.x - sx) * ic, (self.o.z - sz) * ic);
        let (du, dv) = (self.d.x * ic, self.d.z * ic);
        let (iu, iv) = (self.inv.x * c.cell_m, self.inv.z * c.cell_m);
        let last = CELLS as i32 - 1;
        let cell = |v: f32, lo: i32, hi: i32| (v.floor() as i32).clamp(lo, hi);
        let (east, south) = (i32::from(self.d.x > 0.0), i32::from(self.d.z > 0.0));
        let (su, sv) = (2 * east - 1, 2 * south - 1);
        const S: i32 = SKIP as i32;
        let mut t = t0;
        let mut bi = cell(uo + du * t, 0, last) / S;
        let mut bk = cell(vo + dv * t, 0, last) / S;
        loop {
            // The 8 × 8 field and when the ray leaves it.
            let (i0, k0) = (bi * S, bk * S);
            let (i1, k1) = ((i0 + S - 1).min(last), (k0 + S - 1).min(last));
            let tu = ((if east == 1 { i1 + 1 } else { i0 }) as f32 - uo) * iu;
            let tv = ((if south == 1 { k1 + 1 } else { k0 }) as f32 - vo) * iv;
            let out = tu.min(tv).min(t1).max(t);
            let mut low = self.y(t).min(self.y(out));
            if self.face == 0 {
                // The roof the ray starts on counts, though it is below.
                low -= ON_ROOF_M;
            }
            if low <= c.tops[bk as usize * SKIPS + bi as usize] {
                let mut i = cell(uo + du * t, i0, i1);
                let mut k = cell(vo + dv * t, k0, k1);
                loop {
                    let cu = ((i + east) as f32 - uo) * iu;
                    let cv = ((k + south) as f32 - vo) * iv;
                    let next = cu.min(cv).min(out).max(t);
                    if self.cell(c, i, k, [uo, vo, du, dv], t, next) {
                        return true;
                    }
                    t = next;
                    if cu < cv {
                        i += su;
                        self.face = 1;
                        if i < i0 || i > i1 {
                            break;
                        }
                    } else {
                        k += sv;
                        self.face = 2;
                        if k < k0 || k > k1 {
                            break;
                        }
                    }
                    if t >= out {
                        break;
                    }
                }
            } else {
                self.void = None;
                self.roof = f32::NEG_INFINITY;
            }
            t = out;
            if t >= t1 {
                return false;
            }
            if tu < tv {
                bi += su;
                self.face = 1;
            } else {
                bk += sv;
                self.face = 2;
            }
            if bi < 0 || bk < 0 || bi >= SKIPS as i32 || bk >= SKIPS as i32 {
                return false;
            }
        }
    }

    /// Through one cell from `t0` to `t1`; true: the ray ends here.
    #[inline(always)]
    fn cell(
        &mut self,
        c: &Columns,
        i: i32,
        k: i32,
        [uo, vo, du, dv]: [f32; 4],
        t0: f32,
        t1: f32,
    ) -> bool {
        let (iu, ku) = (i as usize, k as usize);
        let at = ku * CELLS + iu;
        let row = &c.corners[ku * CORNERS + iu..ku * CORNERS + iu + CORNERS + 2];
        let q = [row[0], row[1], row[CORNERS], row[CORNERS + 1]];
        let high = c.base + f32::from(q[0].max(q[1]).max(q[2]).max(q[3])) * c.step;
        let (y0, y1) = (self.y(t0), self.y(t1));
        let low = y0.min(y1);
        let solid = c.solid.get(at).copied().unwrap_or(0);
        let mut stop = None;
        if solid != 0 || low <= high {
            let g = GroundUnder {
                h: q.map(|v| c.base + f32::from(v) * c.step),
                a: uo - i as f32,
                b: vo - k as f32,
                da: du,
                db: dv,
            };
            stop = if solid == 0 {
                self.ground(c, at, &g, t0, t1)
            } else {
                self.solids(c, at, solid, &g, t0, t1)
            };
        } else {
            self.void = None;
            self.roof = f32::NEG_INFINITY;
        }
        // The crowns up to there.
        if let Some(w) = c.crowns.get(at)
            && w[1] > 0
        {
            let mid = c.base + (f32::from(q[1]) + f32::from(q[2])) * 0.5 * c.step;
            let (lo, hi) = (
                mid + f32::from(w[0]) * (1.0 / CROWN_STEPS),
                mid + f32::from(w[1]) * (1.0 / CROWN_STEPS),
            );
            if low < hi && y0.max(y1) > lo {
                let (a, b) = ((lo - self.o.y) * self.inv.y, (hi - self.o.y) * self.inv.y);
                let from = a.min(b).max(t0);
                let to = a.max(b).min(stop.map_or(t1, |h: Hit| h.t));
                if to > from && self.crown(c, *w, from, to) {
                    return true;
                }
            }
        }
        self.hit = stop;
        stop.is_some()
    }

    /// Through crowns `w` from `from` to `to`; true: the ray ends there.
    fn crown(&mut self, c: &Columns, w: [u8; 4], from: f32, to: f32) -> bool {
        let density = f32::from(w[2]) * (1.0 / DENSITY_STEPS);
        let d = (to - from) * density;
        if let Crowns::Stop(limit) = self.crowns
            && self.tau + d >= limit
        {
            self.hit = Some(Hit {
                t: from + (limit - self.tau) / density,
                kind: HitKind::Crown,
                normal: -self.d,
                colour: c.crown_colours[usize::from(w[3])],
            });
            return true;
        }
        self.tau += d;
        if self.crowns == Crowns::Thin {
            let left = (-self.tau).exp();
            let taken = self.through - left;
            let rgb = linear(c.crown_colours[usize::from(w[3])]);
            // More of it at the near end of the stretch: the mean of
            // 1/d − 1/(e^d − 1), as its series.
            let deep = if d < 3.0 {
                0.5 - d * (1.0 / 12.0) + d * d * d * (1.0 / 720.0)
            } else {
                1.0 / d
            };
            self.sum_t += taken * (from + (to - from) * deep);
            for (s, v) in self.sum_c.iter_mut().zip(rgb) {
                *s += taken * v;
            }
            self.through = left;
        } else if self.crowns == Crowns::Shade && self.tau > DARK {
            self.hit = Some(Hit {
                t: to,
                kind: HitKind::Crown,
                normal: -self.d,
                colour: [0; 3],
            });
            return true;
        }
        false
    }

    /// The upright face the ray came in through.
    fn side(&self) -> Vec3 {
        match self.face {
            1 => Vec3::new(-self.d.x.signum(), 0.0, 0.0),
            2 => Vec3::new(0.0, 0.0, -self.d.z.signum()),
            _ => -self.d,
        }
    }

    /// The ground's hit at `t`.
    fn on_ground(&self, c: &Columns, at: usize, g: &GroundUnder, t: f32) -> Hit {
        let [r, gr, b, kind] = c.ground[at];
        Hit {
            t,
            kind: floor_kind(Some(GroundKind::of(kind))),
            normal: g.normal(g.far(t), c.cell_m),
            colour: [r, gr, b],
        }
    }

    /// The ground met from the side, below its surface: a tunnel's wall, a
    /// cutting's; else the small step where two levels meet.
    fn ground_side(&self, c: &Columns, at: usize, g: &GroundUnder, t: f32) -> Hit {
        match self.void {
            Some(v) => Hit {
                t,
                kind: HitKind::Wall,
                normal: self.side(),
                colour: v.side,
            },
            None => self.on_ground(c, at, g, t),
        }
    }

    /// A cell with nothing but ground.
    #[inline(always)]
    fn ground(&mut self, c: &Columns, at: usize, g: &GroundUnder, t0: f32, t1: f32) -> Option<Hit> {
        let far = g.far(t0 + 1e-6);
        let f0 = self.y(t0) - g.on(far, t0);
        let hit = if f0 < 0.0 {
            // From a neighbour whose edge is this one: rounding, or below
            // the ground.
            Some(self.ground_side(c, at, g, t0))
        } else {
            self.falls(g, t0, t1).map(|t| self.on_ground(c, at, g, t))
        };
        self.void = None;
        self.roof = f32::NEG_INFINITY;
        hit
    }

    /// When the ray goes under the ground between `t0` and `t1`.
    #[inline(always)]
    fn falls(&self, g: &GroundUnder, t0: f32, t1: f32) -> Option<f32> {
        let cross = |far: bool, a: f32, b: f32| {
            let (f0, f1) = (self.y(a) - g.on(far, a), self.y(b) - g.on(far, b));
            (f0 >= 0.0 && f1 < 0.0).then(|| a + (b - a) * f0 / (f0 - f1))
        };
        match g.diagonal(t0, t1) {
            Some(td) => {
                let first = g.far(t0);
                cross(first, t0, td).or_else(|| cross(!first, td, t1))
            }
            None => cross(g.far((t0 + t1) * 0.5), t0, t1),
        }
    }

    /// A cell with solids.
    fn solids(
        &mut self,
        c: &Columns,
        at: usize,
        first: u16,
        g: &GroundUnder,
        t0: f32,
        t1: f32,
    ) -> Option<Hit> {
        let s = &c.solids[usize::from(first)];
        let y0 = self.y(t0);
        let before = self.roof;
        if s.next == 0 && s.kind == SolidKind::Block {
            // A house: the commonest.
            self.roof = s.hi;
            self.void = None;
            if self.goes_through(s.hi, before, y0, c) {
                return None;
            }
            if y0 < s.hi {
                return Some(self.block_side(c, s, before, t0));
            }
            let t = (s.hi - self.o.y) * self.inv.y;
            if self.d.y < 0.0 && t < t1 {
                // The ground may stand over a low block.
                return match self.falls(g, t0, t) {
                    Some(tg) => Some(self.on_ground(c, at, g, tg)),
                    None => Some(self.top_of(s, t.max(t0))),
                };
            }
            return self.falls(g, t0, t1).map(|t| self.on_ground(c, at, g, t));
        }
        let mut list = [Solid::default(); MAX_CHAIN];
        let mut n = c.chain(at, &mut list);
        let top = list[..n]
            .iter()
            .filter(|s| s.kind == SolidKind::Block)
            .map(|s| s.hi)
            .fold(f32::NEG_INFINITY, f32::max);
        if self.goes_through(top, before, y0, c) {
            // The block is not in the way, the rest is.
            let mut kept = 0;
            for i in 0..n {
                if list[i].kind != SolidKind::Block {
                    list[kept] = list[i];
                    kept += 1;
                }
            }
            n = kept;
        }
        let list = &list[..n];
        let hit = self.spans(c, at, list, g, t0, t1);
        self.roof = top;
        let y1 = self.y(t1);
        self.void = list
            .iter()
            .find(|s| s.kind == SolidKind::Void && y1 > s.lo && y1 < s.hi)
            .copied();
        hit
    }

    /// Whether the ray, at height `y`, starts on or climbs through the steps
    /// of a sloping roof or road whose top is `hi` here and `before` in the
    /// cell before.
    #[inline(always)]
    fn goes_through(&mut self, hi: f32, before: f32, y: f32, c: &Columns) -> bool {
        let deep = ROOF_STEP_CELLS * c.cell_m;
        if self.face == 0 {
            // On it, or on the riser of a step (a hit there is a hit on the
            // slope).
            self.climbs = self.d.y > 0.0 && y < hi + ON_ROOF_M && y > hi - deep;
            return self.climbs && y < hi;
        }
        if y >= hi {
            self.climbs &= y < hi + ON_ROOF_M;
            return false;
        }
        let along = self.d.x.abs().max(self.d.z.abs());
        let step = hi - before;
        self.climbs && step < deep && self.d.y * c.cell_m > step * along
    }

    fn top_of(&self, s: &Solid, t: f32) -> Hit {
        Hit {
            t,
            kind: floor_kind(s.floor),
            normal: Vec3::Y,
            colour: s.top,
        }
    }

    /// Block `s` met from the side at `t`; `roof`: the top of the building
    /// the ray comes from.
    fn block_side(&self, c: &Columns, s: &Solid, roof: f32, t: f32) -> Hit {
        let y = self.y(t);
        if roof > f32::NEG_INFINITY && y > s.hi - ROOF_STEP_CELLS * c.cell_m && self.face != 0 {
            // Up the slope of a roof: a hit on it, just inside its cell.
            let across = if self.face == 1 {
                self.inv.x
            } else {
                self.inv.z
            };
            return self.top_of(s, t + (across.abs() * 1e-3).min(0.02));
        }
        Hit {
            t,
            kind: HitKind::Wall,
            normal: self.side(),
            colour: s.side,
        }
    }

    /// A cell with several spans: from surface to surface.
    fn spans(
        &self,
        c: &Columns,
        at: usize,
        list: &[Solid],
        g: &GroundUnder,
        t0: f32,
        t1: f32,
    ) -> Option<Hit> {
        // Where the ray may go into or out of something.
        let mut cuts = [t1; 2 * MAX_CHAIN + 5];
        let mut n = 0;
        let mut add = |t: f32| {
            if t > t0 && t < t1 {
                cuts[n] = t;
                n += 1;
            }
        };
        for s in list {
            add((s.lo - self.o.y) * self.inv.y);
            add((s.hi - self.o.y) * self.inv.y);
        }
        let mid = g.diagonal(t0, t1);
        let (a, b) = (g.far(t0 + 1e-6), g.far(t1 - 1e-6));
        let root = |far: bool| {
            // Linear over one triangle.
            let (f0, f1) = (self.y(t0) - g.on(far, t0), self.y(t1) - g.on(far, t1));
            t0 + (t1 - t0) * f0 / (f0 - f1)
        };
        add(root(a));
        if let Some(td) = mid {
            add(td);
            add(root(b));
        }
        cuts[n] = t1;
        let cuts = &mut cuts[..=n];
        cuts.sort_unstable_by(f32::total_cmp);
        let mut from = t0;
        for &to in cuts.iter() {
            if to - from < 1e-5 && to < t1 {
                continue;
            }
            let tm = (from + to) * 0.5;
            let ground = g.on(g.far(tm), tm);
            if let Some(what) = solid_at(list, self.y(tm), ground) {
                return Some(self.span_hit(c, at, list, g, what, from, from <= t0));
            }
            from = to;
        }
        None
    }

    /// The hit on span `what` at `t`; `side`: at the cell's edge.
    #[expect(clippy::too_many_arguments)]
    fn span_hit(
        &self,
        c: &Columns,
        at: usize,
        list: &[Solid],
        g: &GroundUnder,
        what: usize,
        t: f32,
        side: bool,
    ) -> Hit {
        let own = list.get(what);
        if side {
            return match (own, self.void) {
                (Some(s), _) if s.kind == SolidKind::Block && self.void.is_none() => {
                    self.block_side(c, s, self.roof, t)
                }
                (Some(s), None) => Hit {
                    t,
                    kind: HitKind::Wall,
                    normal: self.side(),
                    colour: s.side,
                },
                (_, _) => self.ground_side(c, at, g, t),
            };
        }
        let down = self.d.y < 0.0;
        // Out of a void: onto its floor or against its ceiling.
        let before = self.y(t) - self.d.y.signum() * 1e-3;
        let void = list.iter().find(|s| {
            s.kind == SolidKind::Void
                && before > s.lo
                && before < s.hi
                && own.is_none_or(|o| o.kind == SolidKind::Block)
        });
        if let Some(v) = void {
            return if down {
                self.top_of(v, t)
            } else {
                Hit {
                    t,
                    kind: HitKind::Under,
                    normal: -Vec3::Y,
                    colour: v.under,
                }
            };
        }
        match own {
            None => self.on_ground(c, at, g, t),
            Some(s) if down => self.top_of(s, t),
            Some(s) => Hit {
                t,
                kind: HitKind::Under,
                normal: -Vec3::Y,
                colour: s.under,
            },
        }
    }
}
