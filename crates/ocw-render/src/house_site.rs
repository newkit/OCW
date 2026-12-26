//! Buildings on slopes (spec 4.8.11): the ground round a building as it is
//! drawn, the wall facing the nearest road (the entrance side, Q1 (a)), the
//! window guard (c) and the openings the world check (d) measures.
//!
//! [`Site::measure`] samples the drawn ground [`FRONT_M`] in front of every
//! wall about every [`SAMPLE_M`] and asks for the nearest road in front of
//! each outer wall; `house_style::resolve_sited` then puts the ground floor
//! at the ground in front of the door (storeys counted from it, the base
//! below, Q2 (a)) and picks the entrance (door, garage, roller shutter; Q3
//! (a) through the regional styles). [`plan_wall`] says, per wall, which
//! bays keep their windows on which storeys – the same plan the meshes
//! (`houses`) and the world check ([`openings`]) use, so what the check
//! counts is what the rider sees.
//!
//! The base is per side (decision 2026-12-25): the floor levels go on below
//! the ground floor, and on every wall the façade comes down to that
//! wall's own ground, bay by bay; the plain base below it is never taller
//! than one storey and [`PLINTH_M`] ([`WallPlan::lower`],
//! [`base_pieces`] for the check `building.base_over_storey`).
//!
//! Pure (no Bevy types beyond glam's vectors), tested headless.

use bevy::math::Vec2;

use crate::house_style::{GarageDoor, HouseSpec, WindowStyle};

/// The ground in front of a wall is sampled this far out (m).
pub const FRONT_M: f32 = 0.6;
/// Samples along a wall at most this far apart (m).
pub const SAMPLE_M: f32 = 0.5;
/// Dips of the ground between the samples are looked for this often (m)…
pub const FINE_M: f32 = 0.05;
/// … round buildings whose ground varies by at least this much (m): less
/// never shows a storey (2.2 m or more) and the plinth below the ground
/// floor, however raised.
pub const FINE_DROP_M: f32 = 1.5;
/// (c) A window's sill stays at least this far above the ground in front
/// of it (m); else the bay stays plain wall on that storey.
pub const SILL_CLEAR_M: f32 = 0.3;
/// (d) A window or door whose opening lies more than this under the drawn
/// ground counts as buried (m).
pub const BURIED_M: f32 = 0.1;
/// Roads farther than this from every wall leave the entrance to the
/// longest wall (m; the road index finds roads this far).
pub const ROAD_REACH_M: f32 = 20.0;
/// An exposed base this tall (m) is a basement storey: small, wide
/// windows, on some houses a garage door at its level.
pub const BASEMENT_M: f32 = 2.5;
/// A garage door needs a road at most this far from the entrance wall (m).
pub const GARAGE_ROAD_M: f32 = 15.0;
/// A roller shutter (garage or shop front) needs the house on a street:
/// a road at most this far from the entrance wall (m).
pub const SHUTTER_ROAD_M: f32 = 10.0;
/// A door is kept when the ground in front of it lies at most this far
/// below the ground floor (beyond its steps, m).
pub const DOOR_DROP_M: f32 = 0.8;
/// Basement windows: width, height and the gap from their top to the
/// ground floor (m).
pub const BASEMENT_WINDOW_M: [f32; 3] = [0.9, 0.5, 0.35];
/// The base per side (decision 2026-12-25): a storey below the ground
/// floor shows where its floor lies at least this far above the ground in
/// front of the wall (m); below it the wall is base.
pub const PLINTH_M: f32 = 0.3;
/// How far a plain base may stand over the rule before the check counts it
/// (m): the plan and the check read the ground at points up to half a step
/// ([`FINE_M`]) apart, which on a cliff at the wall is some centimetres of
/// height (Tenerife: 0.11 m at 0.1 m steps).
pub const BASE_TOLERANCE_M: f32 = 0.2;
/// The storeys below the ground floor are drawn as storeys
/// `LOWER_STOREYS - 1`, `- 2`, … of their own faces, above any real storey:
/// no shop front or door (the shader's storey 0), and their windows are
/// lit apart from those above. Also the most storeys below.
pub const LOWER_STOREYS: u32 = 64;
/// Walls without window bays step their base in pieces about this long (m).
pub const PLAIN_BAY_M: f32 = 3.0;

/// Whether the base is per side (spec 4.8.11, decision 2026-12-25); the
/// environment variable `OCW_HOUSE_BASE_PER_SIDE=0` draws one base from
/// every wall's foot up to the ground floor, as before (for before / after
/// pictures).
pub fn base_per_side_on() -> bool {
    static ON: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        std::env::var("OCW_HOUSE_BASE_PER_SIDE").map_or(true, |v| v != "0" && v != "off")
    });
    *ON
}

/// The ground in front of one wall: `samples[k]` at `(k + 0.5) / n` of its
/// length.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct WallGround {
    pub len: f32,
    pub samples: Vec<f32>,
    /// The ground at the wall itself, where the rider sees wall and ground
    /// meet, at the same places as `samples`: on ground falling away from
    /// the wall it is higher than in front ([`WallGround::highest`]).
    /// Empty: not read (`samples` serve).
    pub face: Vec<f32>,
    /// The lowest drawn ground round each sample (its stretch of the wall
    /// read every [`FINE_M`]), so a dip between two samples counts for the
    /// base ([`WallGround::lowest`]); read only where a storey can show
    /// below the ground floor, else empty.
    pub dips: Vec<f32>,
}

impl WallGround {
    /// The lowest ground between `a` and `b` metres along the wall, dips
    /// between the samples included.
    pub fn lowest(&self, a: f32, b: f32) -> Option<f32> {
        let lo = self.span(a, b)?.0;
        let w = self.len / self.dips.len().max(1) as f32;
        Some(
            self.dips
                .iter()
                .enumerate()
                .filter(|(k, _)| (*k as f32 + 1.0) * w >= a && *k as f32 * w <= b)
                .fold(lo, |lo, (_, d)| lo.min(*d)),
        )
    }

    /// The ground at `s` metres along the wall (linear between samples).
    pub fn at(&self, s: f32) -> Option<f32> {
        self.read(&self.samples, s)
    }

    fn read(&self, samples: &[f32], s: f32) -> Option<f32> {
        let n = samples.len();
        if n == 0 || self.len <= 0.0 {
            return None;
        }
        let f = (s / self.len * n as f32 - 0.5).clamp(0.0, (n - 1) as f32);
        let i = (f.floor() as usize).min(n - 1);
        let j = (i + 1).min(n - 1);
        let t = f - i as f32;
        Some(samples[i] * (1.0 - t) + samples[j] * t)
    }

    /// The lowest and highest ground between `a` and `b` metres along the
    /// wall (the samples inside and the ends).
    pub fn span(&self, a: f32, b: f32) -> Option<(f32, f32)> {
        self.span_of(&self.samples, a, b)
    }

    /// The highest ground between `a` and `b` metres along the wall, in
    /// front of it and at the wall itself: what a window has to clear.
    pub fn highest(&self, a: f32, b: f32) -> Option<f32> {
        let hi = self.span(a, b)?.1;
        Some(self.span_of(&self.face, a, b).map_or(hi, |v| v.1.max(hi)))
    }

    fn span_of(&self, samples: &[f32], a: f32, b: f32) -> Option<(f32, f32)> {
        let (a, b) = (a.min(b).max(0.0), a.max(b).min(self.len));
        let (mut lo, mut hi) = (self.read(samples, a)?, self.read(samples, a)?);
        let mut add = |v: f32| {
            lo = lo.min(v);
            hi = hi.max(v);
        };
        add(self.read(samples, b)?);
        let n = samples.len();
        for (k, v) in samples.iter().enumerate() {
            let s = (k as f32 + 0.5) / n as f32 * self.len;
            if s > a && s < b {
                add(*v);
            }
        }
        Some((lo, hi))
    }
}

/// Where the ground and the roads come from: the drawn ground's height at
/// (x, z) and the nearest road (its centre line's nearest point and the
/// distance to its surface's edge, within [`ROAD_REACH_M`]).
pub struct SiteSource<'a> {
    pub ground: &'a dyn Fn(f32, f32) -> Option<f32>,
    pub road: &'a dyn Fn([f32; 2]) -> Option<([f32; 2], f32)>,
}

/// The ground round a building as it is drawn (spec 4.8.11).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Site {
    /// Per ring (the outline, then the courtyards) per wall (edge `i` from
    /// point `i` to `i + 1`).
    pub rings: Vec<Vec<WallGround>>,
    /// Per outer wall: the distance to the edge of the nearest road in
    /// front of it (`None`: none within reach, or behind the wall).
    pub road_m: Vec<Option<f32>>,
    /// The lowest (the dips between the samples included: the walls' foot
    /// goes under it), highest and mean ground under and round the
    /// footprint.
    pub low: f32,
    pub high: f32,
    pub mean: f32,
    /// The drawn ground in front of the door, read like the world check
    /// reads it ([`ground_in_front`]; [`Site::read_door`]): the door's
    /// threshold and the ground floor stand on this one reading, so a door
    /// never sits under the drawn ground. `None`: not read (the wall
    /// samples serve).
    pub door: Option<DoorGround>,
}

/// Whether the door's ground is read from the drawn ground (spec 4.8.11
/// (d), `Site::read_door`); the environment variable
/// `OCW_HOUSE_DOOR_READ=0` reads only the wall's samples, as before (for
/// before / after pictures).
pub fn door_read_on() -> bool {
    static ON: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        std::env::var("OCW_HOUSE_DOOR_READ").map_or(true, |v| v != "0" && v != "off")
    });
    *ON
}

/// The drawn ground in front of a door (spec 4.8.11 (d)): the door on
/// outer wall `wall`, bay `bay`, and the highest drawn ground across it
/// [`FRONT_M`] in front of the wall.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DoorGround {
    pub wall: usize,
    pub bay: u32,
    pub ground: f32,
}

/// Where a door goes: outer wall `wall`, bay `bay`, from `a` to `b` metres
/// along the wall.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DoorSpot {
    pub wall: usize,
    pub bay: u32,
    pub a: f32,
    pub b: f32,
}

fn outward(a: Vec2, c: Vec2) -> Vec2 {
    let d = (c - a).normalize_or_zero();
    Vec2::new(d.y, -d.x)
}

fn inside(ring: &[[f32; 2]], p: Vec2) -> bool {
    let mut c = false;
    let n = ring.len();
    for i in 0..n {
        let (a, b) = (ring[i], ring[(i + n - 1) % n]);
        if (a[1] > p.y) != (b[1] > p.y) && p.x < (b[0] - a[0]) * (p.y - a[1]) / (b[1] - a[1]) + a[0]
        {
            c = !c;
        }
    }
    c
}

impl Site {
    /// Measures the ground round a footprint (`outline` counter-clockwise,
    /// `holes` clockwise in (x, z), as `Building` keeps them); `None` when
    /// the ground is missing all round it.
    pub fn measure(
        outline: &[[f32; 2]],
        holes: &[Vec<[f32; 2]>],
        src: &SiteSource,
    ) -> Option<Site> {
        if outline.len() < 3 {
            return None;
        }
        let mut all: Vec<f32> = Vec::new();
        // The samples, `None` where the ground is missing (a building on
        // the package's border): filled in below from the wall's nearest
        // sample, else the building's mean, so such a building still
        // stands on its site and never falls back to the old drawing.
        let mut raw: Vec<Vec<(f32, Vec<Option<f32>>)>> = Vec::new();
        for ring in std::iter::once(outline).chain(holes.iter().map(Vec::as_slice)) {
            let n = ring.len();
            let mut walls = Vec::with_capacity(n);
            for i in 0..n {
                let (a, c) = (Vec2::from(ring[i]), Vec2::from(ring[(i + 1) % n]));
                let len = a.distance(c);
                let k = (len / SAMPLE_M).ceil().max(1.0) as usize;
                let o = outward(a, c) * FRONT_M;
                let samples: Vec<Option<f32>> = (0..k)
                    .map(|j| {
                        let p = a.lerp(c, (j as f32 + 0.5) / k as f32) + o;
                        (src.ground)(p.x, p.y)
                    })
                    .collect();
                all.extend(samples.iter().flatten());
                walls.push((len, samples));
            }
            raw.push(walls);
        }
        if all.is_empty() {
            return None;
        }
        let fallback = all.iter().sum::<f32>() / all.len() as f32;
        let rings: Vec<Vec<WallGround>> = raw
            .into_iter()
            .map(|walls| {
                walls
                    .into_iter()
                    .map(|(len, s)| WallGround {
                        len,
                        samples: (0..s.len())
                            .map(|j| {
                                (0..s.len())
                                    .filter_map(|i| s[i].map(|v| (i.abs_diff(j), v)))
                                    .min_by_key(|(d, _)| *d)
                                    .map_or(fallback, |(_, v)| v)
                            })
                            .collect(),
                        face: Vec::new(),
                        dips: Vec::new(),
                    })
                    .collect()
            })
            .collect();
        let mut rings = rings;
        for (ring, walls) in std::iter::once(outline)
            .chain(holes.iter().map(Vec::as_slice))
            .zip(&mut rings)
        {
            for (i, g) in walls.iter_mut().enumerate() {
                let (a, c) = (Vec2::from(ring[i]), Vec2::from(ring[(i + 1) % ring.len()]));
                let k = g.samples.len() as f32;
                g.face = g
                    .samples
                    .iter()
                    .enumerate()
                    .map(|(j, v)| {
                        let p = a.lerp(c, (j as f32 + 0.5) / k);
                        (src.ground)(p.x, p.y).unwrap_or(*v)
                    })
                    .collect();
            }
        }
        let (lo, hi) = all
            .iter()
            .fold((f32::MAX, f32::MIN), |(l, h), v| (l.min(*v), h.max(*v)));
        if hi - lo >= FINE_DROP_M {
            for (ring, walls) in std::iter::once(outline)
                .chain(holes.iter().map(Vec::as_slice))
                .zip(&mut rings)
            {
                for (i, g) in walls.iter_mut().enumerate() {
                    let n = g.samples.len();
                    let w = g.len / n as f32;
                    g.dips = (0..n)
                        .map(|k| {
                            let (a, b) = (k as f32 * w, (k + 1) as f32 * w);
                            range_in_front(ring, i, [a, b], FRONT_M, FINE_M, src.ground)
                                .map_or(g.samples[k], |v| v.0.min(g.samples[k]))
                        })
                        .collect();
                }
            }
        }
        // The ground under the footprint (a 4 m grid inside, as the world
        // builder measures it).
        let (mut lo, mut hi) = (Vec2::splat(f32::INFINITY), Vec2::splat(f32::NEG_INFINITY));
        for p in outline {
            lo = lo.min(Vec2::from(*p));
            hi = hi.max(Vec2::from(*p));
        }
        let mut z = lo.y + 2.0;
        while z < hi.y {
            let mut x = lo.x + 2.0;
            while x < hi.x {
                let p = Vec2::new(x, z);
                if inside(outline, p)
                    && !holes.iter().any(|h| inside(h, p))
                    && let Some(h) = (src.ground)(x, z)
                {
                    all.push(h);
                }
                x += 4.0;
            }
            z += 4.0;
        }
        // The walls' foot goes under the dips too: a storey shown below the
        // ground floor may end in one ([`WallGround::lowest`]).
        let low = rings
            .iter()
            .flatten()
            .flat_map(|g| g.dips.iter())
            .chain(&all)
            .copied()
            .fold(f32::INFINITY, f32::min);
        let high = all.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        let mean = all.iter().sum::<f32>() / all.len().max(1) as f32;
        let n = outline.len();
        let road_m = (0..n)
            .map(|i| {
                let (a, c) = (Vec2::from(outline[i]), Vec2::from(outline[(i + 1) % n]));
                let len = a.distance(c);
                if len < 1.0 {
                    return None;
                }
                let m = (a + c) / 2.0;
                let o = outward(a, c);
                let (q, edge) = (src.road)((m + o * FRONT_M).to_array())?;
                let d = Vec2::from(q) - m;
                // In front of the wall: the road's nearest point lies on
                // the wall's outer side (roads along a wall count).
                (d.length() < 1e-3 || d.normalize().dot(o) > 0.35).then_some(edge.max(0.0))
            })
            .collect();
        Some(Site {
            rings,
            road_m,
            low,
            high,
            mean,
            door: None,
        })
    }

    /// Reads the drawn ground in front of the door at `spot` of `outline`
    /// the way the world check reads it ([`ground_in_front`]) – the one
    /// reading the ground floor, the door's threshold and the check share.
    pub fn read_door(
        &mut self,
        outline: &[[f32; 2]],
        spot: DoorSpot,
        ground: &dyn Fn(f32, f32) -> Option<f32>,
    ) {
        self.door =
            ground_in_front(outline, spot.wall, spot.a, spot.b, ground).map(|g| DoorGround {
                wall: spot.wall,
                bay: spot.bay,
                ground: g,
            });
    }

    /// The drawn ground read in front of the door in bay `bay` of outer
    /// wall `wall`, if [`Site::read_door`] read that door.
    pub fn door_ground(&self, wall: usize, bay: u32) -> Option<f32> {
        self.door
            .filter(|d| d.wall == wall && d.bay == bay)
            .map(|d| d.ground)
    }

    pub fn wall(&self, ring: usize, wall: usize) -> Option<&WallGround> {
        self.rings.get(ring).and_then(|r| r.get(wall))
    }

    /// The outer wall facing the nearest road (spec 4.8.11 Q1 (a)): of the
    /// walls of at least 3 m with a road in front, the nearest road, then
    /// the longer wall; `None`: no road within reach.
    pub fn road_wall(&self) -> Option<(usize, f32)> {
        let walls = self.rings.first()?;
        self.road_m
            .iter()
            .enumerate()
            .filter_map(|(i, d)| Some((i, (*d)?, walls.get(i)?.len)))
            .filter(|(_, _, len)| *len >= 3.0)
            .min_by(|a, b| a.1.total_cmp(&b.1).then(b.2.total_cmp(&a.2)))
            .map(|(i, d, _)| (i, d))
    }
}

/// Bay `k` of `count` on a wall of `len` metres: (start, end) along it.
pub fn bay_span(len: f32, count: u32, k: u32) -> (f32, f32) {
    let w = len / count.max(1) as f32;
    (k as f32 * w, (k + 1) as f32 * w)
}

/// The plan of one wall's façade: bays, the lowest storey with a window
/// per bay (the window guard, (c)), the door's bay and the basement
/// windows.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct WallPlan {
    pub count: u32,
    /// Texture scale along the wall (`houses::bays`).
    pub scale: f32,
    /// Per bay: the lowest storey with a window (`levels` or more: none).
    pub first: Vec<u32>,
    /// Door bay + 1 (0: no door on this wall).
    pub door: u32,
    /// Bays with a basement window (in the base, (a)).
    pub basement: Vec<u32>,
    /// The storeys below the ground floor, per bay (a wall without window
    /// bays: per piece of about [`PLAIN_BAY_M`]); empty: none on this wall
    /// (the base, if any, ends at the ground floor).
    pub lower: Vec<Lower>,
}

/// One bay's storeys below the ground floor (the base per side, decision
/// 2026-12-25).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Lower {
    /// Storeys of façade below the ground floor; the base ends below them.
    pub down: u32,
    /// How many of them, from the top, have a window (the window guard).
    pub shown: u32,
}

/// Runs of neighbouring equal items: (first, end, item).
fn runs_of<T: PartialEq + Copy>(v: impl Iterator<Item = T>) -> Vec<(u32, u32, T)> {
    let mut out: Vec<(u32, u32, T)> = Vec::new();
    for (k, f) in v.enumerate() {
        match out.last_mut() {
            Some(r) if r.2 == f => r.1 = k as u32 + 1,
            _ => out.push((k as u32, k as u32 + 1, f)),
        }
    }
    out
}

impl WallPlan {
    /// Where the base ends: (from, to along a wall of `len` metres, storeys
    /// of façade below the ground floor); one piece where the wall has no
    /// storey below.
    pub fn base_runs(&self, len: f32) -> Vec<(f32, f32, u32)> {
        let n = self.lower.len() as u32;
        if n == 0 {
            return vec![(0.0, len, 0)];
        }
        runs_of(self.lower.iter().map(|l| l.down))
            .into_iter()
            .map(|(a, b, d)| (bay_span(len, n, a).0, bay_span(len, n, b - 1).1, d))
            .collect()
    }

    /// The façade below the ground floor: (from, to along the wall, its
    /// storeys) in runs of equal bays with a storey there.
    pub fn lower_runs(&self, len: f32) -> Vec<(f32, f32, Lower)> {
        let n = self.lower.len() as u32;
        runs_of(self.lower.iter().copied())
            .into_iter()
            .filter(|(_, _, l)| l.down > 0)
            .map(|(a, b, l)| (bay_span(len, n, a).0, bay_span(len, n, b - 1).1, l))
            .collect()
    }

    /// The storeys of façade below the ground floor in window bay `k`.
    pub fn down(&self, k: u32) -> u32 {
        self.lower.get(k as usize).map_or(0, |l| l.down)
    }

    /// Runs of neighbouring bays with the same lowest window storey:
    /// (first bay, end bay, storey).
    pub fn runs(&self) -> Vec<(u32, u32, u32)> {
        runs_of(self.first.iter().copied())
    }
}

/// The window's sill above its storey's floor and its width on a wall
/// (m): a shop front on the ground floor is wider and lower.
pub fn window_box(s: &WindowStyle, storey: u32, storey_h: f32, scale: f32) -> (f32, f32, f32) {
    let bay_w = s.bay_m / scale.max(1e-3);
    if s.shopfront && storey == 0 {
        (0.45, bay_w * 0.8, (storey_h - 0.9).min(2.6))
    } else {
        (s.sill_m, s.width_m / scale.max(1e-3), s.height_m)
    }
}

/// The width a window takes on a wall with its shutters (m): they hang left
/// and right of it, each half its width, at its height (`building.wesl`).
pub fn window_span(s: &WindowStyle, storey: u32, storey_h: f32, scale: f32) -> f32 {
    let w = window_box(s, storey, storey_h, scale).1;
    if s.shutters.is_some() && !(s.shopfront && storey == 0) {
        2.0 * w
    } else {
        w
    }
}

/// The plan of wall `wall` of ring `ring` (`len` m, the outline's, whatever
/// the level of detail) of a building drawn as `h`. `legacy_door`: the door's bay
/// + 1 the drawing without a site gives this wall (the old rule).
pub fn plan_wall(
    h: &HouseSpec,
    style: Option<&WindowStyle>,
    ring: usize,
    wall: usize,
    len: f32,
    site: Option<&Site>,
    legacy_door: u32,
) -> WallPlan {
    let on_site = site
        .filter(|_| h.footing.base.is_some())
        .and_then(|st| st.wall(ring, wall));
    let Some(s) = style else {
        return WallPlan {
            scale: 1.0,
            lower: on_site.map_or(Vec::new(), |g| lower_storeys(h, g, len, 0)),
            ..Default::default()
        };
    };
    let (count, scale) = crate::houses::bays(len, s.bay_m);
    let mut plan = WallPlan {
        count,
        scale,
        first: vec![0; count as usize],
        door: 0,
        basement: Vec::new(),
        lower: on_site.map_or(Vec::new(), |g| lower_storeys(h, g, len, count)),
    };
    if count == 0 {
        return plan;
    }
    let f = &h.footing;
    let Some(g) = on_site else {
        plan.door = legacy_door.min(count);
        return plan;
    };
    let levels = u32::from(h.levels);
    let bay_w = len / count as f32;
    // The door: on its wall at the ground in front of it.
    if let Some(d) = f.door.filter(|d| ring == 0 && usize::from(d.wall) == wall) {
        let k = u32::from(d.bay).min(count - 1);
        let c = (k as f32 + 0.5) * bay_w;
        let half = s.door_width_m / scale / 2.0;
        if let Some((lo, hi)) = g.span(c - half, c + half) {
            // The drawn ground in front of the door as the check reads it
            // (`Site::read_door`), else the wall's samples with half the
            // check's tolerance. What the reading lifts the floor above the
            // samples (a crest between them) the steps take on top of
            // their usual drop.
            let top = hi.max(site.and_then(|st| st.door_ground(wall, k)).unwrap_or(hi));
            if top <= h.ground_y + BURIED_M / 2.0
                && lo >= h.ground_y - f.raise - DOOR_DROP_M - (top - hi)
            {
                plan.door = k + 1;
            }
        }
    }
    let garage = f
        .garage
        .filter(|gd| ring == 0 && usize::from(gd.wall) == wall);
    let lower_h = h.lower_storey_m();
    for k in 0..count {
        let c = (k as f32 + 0.5) * bay_w;
        // The windows below the ground floor, from the top down (the
        // window guard; the same windows as an upper storey's).
        if let Some(l) = plan.lower.get_mut(k as usize) {
            let sill = window_box(s, 1, lower_h, scale).0;
            let w = window_span(s, 1, lower_h, scale);
            let hi = g.highest(c - w / 2.0, c + w / 2.0);
            l.shown = (1..=l.down)
                .take_while(|i| {
                    let y = h.ground_y - *i as f32 * lower_h + sill;
                    hi.is_some_and(|hi| y >= hi + SILL_CLEAR_M)
                        && !garage.is_some_and(|gd| covers(&gd, c, w, y))
                })
                .count() as u32;
        }
        if plan.door == k + 1 {
            continue; // the door's bay keeps its ground floor
        }
        let mut first = levels;
        for storey in 0..levels {
            let sill = window_box(s, storey, h.storey_h, scale).0;
            let w = window_span(s, storey, h.storey_h, scale);
            let Some(hi) = g.highest(c - w / 2.0, c + w / 2.0) else {
                first = 0;
                break;
            };
            let y = h.ground_y + storey as f32 * h.storey_h + sill;
            let hidden = garage.is_some_and(|gd| covers(&gd, c, w, y));
            if y >= hi + SILL_CLEAR_M && !hidden {
                first = storey;
                break;
            }
        }
        plan.first[k as usize] = first;
        // Basement windows where a storey of base shows.
        let [bw, bh, gap] = BASEMENT_WINDOW_M;
        let bw = bw.min(bay_w * 0.6);
        let top = h.base_top(plan.down(k));
        let bottom = top - gap - bh;
        if let Some(hi) = g.highest(c - bw / 2.0, c + bw / 2.0)
            && top - hi >= BASEMENT_M
            && bottom >= hi + SILL_CLEAR_M
            && bottom >= h.wall_bottom
            && !garage.is_some_and(|gd| covers(&gd, c, bw, bottom))
        {
            plan.basement.push(k);
        }
    }
    plan.basement = in_rows(&plan);
    plan
}

/// The basement windows that stand in a row: at least two in neighbouring
/// bays at one level, or the one window of a wall with a single bay. Where
/// the ground rises along a wall only the bay at its low end may show enough
/// base, and a lone small window in a plain patch looks forgotten: such a
/// patch stays plain.
fn in_rows(plan: &WallPlan) -> Vec<u32> {
    let row = |k: u32, j: u32| plan.basement.contains(&j) && plan.down(j) == plan.down(k);
    plan.basement
        .iter()
        .copied()
        .filter(|&k| {
            plan.count == 1 || row(k, k + 1) || k.checked_sub(1).is_some_and(|j| row(k, j))
        })
        .collect()
}

/// The base per side (decision 2026-12-25): how many storeys of façade each
/// bay of a wall (`count` window bays; 0: pieces of about [`PLAIN_BAY_M`])
/// shows below the ground floor – down to the lowest floor level at least
/// [`PLINTH_M`] above the lowest ground in front of the bay, so the plain
/// base below is never taller than a storey and the plinth. A short bump of
/// the ground does not lift the base out of its line (a floor at most
/// [`PLINTH_M`] in the ground there). Empty: none.
fn lower_storeys(h: &HouseSpec, g: &WallGround, len: f32, count: u32) -> Vec<Lower> {
    if !h.footing.per_side || h.ground_y <= h.wall_bottom + 0.01 {
        return Vec::new();
    }
    let n = if count > 0 {
        count
    } else {
        (len / PLAIN_BAY_M).ceil().max(1.0) as u32
    };
    let s = h.lower_storey_m();
    // The storeys that fit above the ground of bay `k` with their floor at
    // least `clear` above it.
    let fits = |k: u32, clear: f32| {
        let (a, b) = bay_span(len, n, k);
        let lo = g.lowest(a, b).unwrap_or(h.ground_y);
        let down = ((h.ground_y - lo - clear) / s + 1e-4).floor().max(0.0);
        (down as u32).min(LOWER_STOREYS - 1)
    };
    let mut down: Vec<u32> = (0..n).map(|k| fits(k, PLINTH_M)).collect();
    // Bumpy ground: a stretch whose base would stand a storey above both
    // its neighbours' for want of a few centimetres goes down with them.
    for (a, b, d) in runs_of(down.clone().into_iter()) {
        let side = |k: Option<&u32>| k.map_or(b - a <= 2, |v| *v > d);
        let before = a.checked_sub(1).and_then(|k| down.get(k as usize));
        if (a > 0 || b < n)
            && side(before)
            && side(down.get(b as usize))
            && (a..b).all(|k| fits(k, -PLINTH_M) > d)
        {
            down[a as usize..b as usize].fill(d + 1);
        }
    }
    let v: Vec<Lower> = down
        .into_iter()
        .map(|down| Lower { down, shown: 0 })
        .collect();
    if v.iter().all(|l| l.down == 0) {
        Vec::new()
    } else {
        v
    }
}

/// Whether a garage door hides a window `w` wide centred `c` along the
/// wall with its sill at `y` (the window lies within the door's height).
fn covers(gd: &GarageDoor, c: f32, w: f32, y: f32) -> bool {
    let (a, b) = (
        gd.at_m - gd.width_m / 2.0 - 0.2,
        gd.at_m + gd.width_m / 2.0 + 0.2,
    );
    c + w / 2.0 > a && c - w / 2.0 < b && y < gd.bottom + gd.height_m + 0.2
}

/// What an opening is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum OpeningKind {
    Window,
    Door,
    Garage,
    BasementWindow,
}

/// An opening in a wall as drawn: along the wall from `a` to `b` metres (a
/// window with its shutters), its lowest point `bottom` (a window's sill, a door's threshold).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Opening {
    pub kind: OpeningKind,
    pub ring: usize,
    pub wall: usize,
    pub a: f32,
    pub b: f32,
    pub bottom: f32,
}

/// One wall of a building with its plan, as `houses` draws it in every level
/// of detail.
#[derive(Debug, Clone, PartialEq)]
pub struct PlannedWall {
    pub ring: usize,
    pub wall: usize,
    pub len: f32,
    pub plan: WallPlan,
}

fn drawn_style<'a>(h: &HouseSpec, windows: &'a [WindowStyle]) -> Option<&'a WindowStyle> {
    h.window
        .filter(|w| usize::from(*w) < crate::house_style::MAX_WINDOW_STYLES)
        .and_then(|w| windows.get(usize::from(w)))
}

/// The wall plans of a building drawn as `h` (its outline and courtyards),
/// the ones `houses` draws in every level of detail; none for a canopy.
pub fn wall_plans(
    outline: &[[f32; 2]],
    holes: &[Vec<[f32; 2]>],
    h: &HouseSpec,
    windows: &[WindowStyle],
    site: Option<&Site>,
) -> Vec<PlannedWall> {
    let mut out = Vec::new();
    if h.canopy {
        return out;
    }
    let style = drawn_style(h, windows);
    let door_at = legacy_door_wall(h, outline);
    for (ri, ring) in std::iter::once(outline)
        .chain(holes.iter().map(Vec::as_slice))
        .enumerate()
    {
        let n = ring.len();
        for i in 0..n {
            let (a, c) = (Vec2::from(ring[i]), Vec2::from(ring[(i + 1) % n]));
            let len = a.distance(c);
            if len < 1e-3 {
                continue;
            }
            let legacy = match door_at {
                Some(d) if ri == 0 && d == i => legacy_door_bay(h, style, len),
                _ => 0,
            };
            out.push(PlannedWall {
                ring: ri,
                wall: i,
                len,
                plan: plan_wall(h, style, ri, i, len, site, legacy),
            });
        }
    }
    out
}

/// The openings of a building drawn as `h` (near level, its outline and
/// courtyards), as `houses` draws them: windows per bay and storey from
/// the wall plans, the door, the garage door, the basement windows.
pub fn openings(
    outline: &[[f32; 2]],
    holes: &[Vec<[f32; 2]>],
    h: &HouseSpec,
    windows: &[WindowStyle],
    site: Option<&Site>,
) -> Vec<Opening> {
    openings_of(&wall_plans(outline, holes, h, windows, site), h, windows)
}

fn openings_of(plans: &[PlannedWall], h: &HouseSpec, windows: &[WindowStyle]) -> Vec<Opening> {
    let mut out = Vec::new();
    if h.canopy {
        return out;
    }
    let style = drawn_style(h, windows);
    for p in plans {
        let (ri, i, plan) = (p.ring, p.wall, &p.plan);
        let Some(s) = style else { continue };
        let bay_w = p.len / plan.count.max(1) as f32;
        for k in 0..plan.count {
            let c = (k as f32 + 0.5) * bay_w;
            let mut window = |w: f32, wh: f32, bottom: f32| {
                if w > 0.0 && wh > 0.0 {
                    out.push(Opening {
                        kind: OpeningKind::Window,
                        ring: ri,
                        wall: i,
                        a: c - w / 2.0,
                        b: c + w / 2.0,
                        bottom,
                    });
                }
            };
            for storey in plan.first[k as usize]..u32::from(h.levels) {
                let (sill, _, wh) = window_box(s, storey, h.storey_h, plan.scale);
                let w = window_span(s, storey, h.storey_h, plan.scale);
                if !(plan.door == k + 1 && storey == 0) {
                    window(w, wh, h.ground_y + storey as f32 * h.storey_h + sill);
                }
            }
            for j in 1..=plan.lower.get(k as usize).map_or(0, |l| l.shown) {
                let (sill, _, wh) = window_box(s, 1, h.lower_storey_m(), plan.scale);
                let w = window_span(s, 1, h.lower_storey_m(), plan.scale);
                window(w, wh, h.base_top(j) + sill);
            }
            if plan.door == k + 1 {
                let half = s.door_width_m / plan.scale / 2.0;
                out.push(Opening {
                    kind: OpeningKind::Door,
                    ring: ri,
                    wall: i,
                    a: c - half,
                    b: c + half,
                    bottom: h.ground_y,
                });
            }
        }
        let [bw, bh, gap] = BASEMENT_WINDOW_M;
        for &k in &plan.basement {
            let c = (k as f32 + 0.5) * bay_w;
            let bw = bw.min(bay_w * 0.6);
            out.push(Opening {
                kind: OpeningKind::BasementWindow,
                ring: ri,
                wall: i,
                a: c - bw / 2.0,
                b: c + bw / 2.0,
                bottom: h.base_top(plan.down(k)) - gap - bh,
            });
        }
    }
    if let Some(g) = h.footing.garage {
        out.push(Opening {
            kind: OpeningKind::Garage,
            ring: 0,
            wall: usize::from(g.wall),
            a: g.at_m - g.width_m / 2.0,
            b: g.at_m + g.width_m / 2.0,
            bottom: g.bottom,
        });
    }
    out
}

/// A piece of plain base as drawn: along wall `wall` of ring `ring` from
/// `a` to `b` metres, its upper edge `top`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BasePiece {
    pub ring: usize,
    pub wall: usize,
    pub a: f32,
    pub b: f32,
    pub top: f32,
}

/// The plain base of a building drawn as `h`, in pieces of at most a bay
/// (about [`PLAIN_BAY_M`] on walls without bays).
pub fn base_pieces(plans: &[PlannedWall], h: &HouseSpec, site: Option<&Site>) -> Vec<BasePiece> {
    let mut out = Vec::new();
    if h.canopy || h.footing.base.is_none() || h.ground_y <= h.wall_bottom + 0.01 {
        return out;
    }
    for p in plans {
        if site.and_then(|s| s.wall(p.ring, p.wall)).is_none() {
            continue;
        }
        let n = match (p.plan.lower.len() as u32, p.plan.count) {
            (0, 0) => (p.len / PLAIN_BAY_M).ceil().max(1.0) as u32,
            (0, c) => c,
            (l, _) => l,
        };
        for k in 0..n {
            let (a, b) = bay_span(p.len, n, k);
            out.push(BasePiece {
                ring: p.ring,
                wall: p.wall,
                a,
                b,
                top: h.base_top(p.plan.down(k)),
            });
        }
    }
    out
}

/// How far a piece of base reaches above the lowest drawn ground in front
/// of it (m); `None`: no ground there.
pub fn base_top_over_ground(
    ring: &[[f32; 2]],
    p: &BasePiece,
    h: &HouseSpec,
    ground: &dyn Fn(f32, f32) -> Option<f32>,
) -> Option<f32> {
    let (lo, _) = ground_range_in_front(ring, p.wall, p.a, p.b, ground)?;
    Some(p.top - lo.max(h.wall_bottom))
}

/// The tallest plain base the rule allows on a building drawn as `h` (m):
/// one storey and the plinth.
pub fn base_limit(h: &HouseSpec) -> f32 {
    h.lower_storey_m() + PLINTH_M
}

/// The wall that gets the door without a site (the old rule: the longest
/// wall of at least 3 m).
pub fn legacy_door_wall(h: &HouseSpec, outline: &[[f32; 2]]) -> Option<usize> {
    if h.canopy {
        None
    } else {
        crate::houses::door_wall(outline)
    }
}

/// The door's bay + 1 on the legacy door wall (the old rule: picked by the
/// building's seed).
pub fn legacy_door_bay(h: &HouseSpec, style: Option<&WindowStyle>, len: f32) -> u32 {
    let Some(s) = style else { return 0 };
    let (count, _) = crate::houses::bays(len, s.bay_m);
    if count == 0 {
        return 0;
    }
    let r = crate::house_style::chance(h.seed, 20);
    ((r * count as f32) as u32).min(count - 1) + 1
}

/// The ground under an opening: the highest drawn ground across it,
/// [`FRONT_M`] in front of its wall; for a window also at the wall itself,
/// where the rider sees it touch the ground.
pub fn ground_at_opening(
    ring: &[[f32; 2]],
    o: &Opening,
    ground: &dyn Fn(f32, f32) -> Option<f32>,
) -> Option<f32> {
    let front = ground_in_front(ring, o.wall, o.a, o.b, ground);
    if !matches!(o.kind, OpeningKind::Window | OpeningKind::BasementWindow) {
        return front;
    }
    let face = range_in_front(ring, o.wall, [o.a, o.b], 0.0, 0.5, ground).map(|v| v.1);
    front.into_iter().chain(face).reduce(f32::max)
}

/// The highest drawn ground from `from` to `to` metres along wall `wall`
/// of `ring`, [`FRONT_M`] in front of it (every 0.5 m and the ends): the
/// world check's reading of an opening, and the door's (spec 4.8.11).
pub fn ground_in_front(
    ring: &[[f32; 2]],
    wall: usize,
    from: f32,
    to: f32,
    ground: &dyn Fn(f32, f32) -> Option<f32>,
) -> Option<f32> {
    ground_range_in_front(ring, wall, from, to, ground).map(|v| v.1)
}

/// The lowest and highest drawn ground from `from` to `to` metres along
/// wall `wall` of `ring`, read as [`ground_in_front`] reads it.
pub fn ground_range_in_front(
    ring: &[[f32; 2]],
    wall: usize,
    from: f32,
    to: f32,
    ground: &dyn Fn(f32, f32) -> Option<f32>,
) -> Option<(f32, f32)> {
    range_in_front(ring, wall, [from, to], FRONT_M, 0.5, ground)
}

/// [`ground_range_in_front`] read `off` metres in front of the wall, every
/// `step` metres and at the ends.
fn range_in_front(
    ring: &[[f32; 2]],
    wall: usize,
    [from, to]: [f32; 2],
    off: f32,
    step: f32,
    ground: &dyn Fn(f32, f32) -> Option<f32>,
) -> Option<(f32, f32)> {
    let n = ring.len();
    if wall >= n {
        return None;
    }
    let (a, c) = (Vec2::from(ring[wall]), Vec2::from(ring[(wall + 1) % n]));
    let len = a.distance(c);
    if len < 1e-3 {
        return None;
    }
    let dir = (c - a) / len;
    let out = outward(a, c) * off;
    let k = ((to - from) / step).ceil().max(1.0) as usize;
    let mut range: Option<(f32, f32)> = None;
    for j in 0..=k {
        let s = (from + (to - from) * j as f32 / k as f32).clamp(0.0, len);
        let p = a + dir * s + out;
        if let Some(h) = ground(p.x, p.y) {
            range = Some(range.map_or((h, h), |(lo, hi)| (lo.min(h), hi.max(h))));
        }
    }
    range
}

/// The world check's counts (spec 4.8.11 (d)): openings drawn and those
/// more than [`BURIED_M`] under the drawn ground.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BuriedCount {
    pub buildings: usize,
    pub windows: usize,
    pub doors: usize,
    pub window_buried: usize,
    pub door_buried: usize,
    /// The buried openings: (x, z, how far under the ground, kind).
    pub places: Vec<([f32; 2], f32, OpeningKind)>,
    /// Buildings with a storey below the ground floor on some wall (the
    /// base per side, decision 2026-12-25).
    pub lowered: usize,
    /// Buildings and walls with a plain base taller than [`base_limit`]
    /// (and [`BURIED_M`]) above the drawn ground.
    pub base_over_buildings: usize,
    pub base_over: usize,
    /// The tallest plain base above the drawn ground (m).
    pub base_max: f32,
    /// The walls whose base is too tall, at its tallest piece: (x, z), its
    /// height and how far that is over the limit (m).
    pub base_places: Vec<([f32; 2], f32, f32)>,
}

impl BuriedCount {
    pub fn add(&mut self, o: &BuriedCount) {
        self.buildings += o.buildings;
        self.windows += o.windows;
        self.doors += o.doors;
        self.window_buried += o.window_buried;
        self.door_buried += o.door_buried;
        self.places.extend(o.places.iter().copied());
        self.lowered += o.lowered;
        self.base_over_buildings += o.base_over_buildings;
        self.base_over += o.base_over;
        self.base_max = self.base_max.max(o.base_max);
        self.base_places.extend(o.base_places.iter().copied());
    }
}

/// Counts the openings of one building and the buried ones against the
/// drawn ground, and its plain bases taller than the rule allows.
pub fn count_buried(
    outline: &[[f32; 2]],
    holes: &[Vec<[f32; 2]>],
    h: &HouseSpec,
    windows: &[WindowStyle],
    site: Option<&Site>,
    ground: &dyn Fn(f32, f32) -> Option<f32>,
) -> BuriedCount {
    let mut c = BuriedCount {
        buildings: 1,
        ..Default::default()
    };
    let ring_of = |r: usize| match r {
        0 => outline,
        r => holes[r - 1].as_slice(),
    };
    let on_wall = |ring: &[[f32; 2]], wall: usize, at: f32| {
        let (a, b) = (
            Vec2::from(ring[wall]),
            Vec2::from(ring[(wall + 1) % ring.len()]),
        );
        (a + (b - a) / a.distance(b).max(1e-3) * at).to_array()
    };
    let plans = wall_plans(outline, holes, h, windows, site);
    c.lowered = usize::from(plans.iter().any(|p| !p.plan.lower.is_empty()));
    // The plain bases, the tallest piece per wall.
    let mut over: Option<(usize, usize, [f32; 2], f32)> = None;
    let limit = base_limit(h);
    for p in base_pieces(&plans, h, site) {
        let ring = ring_of(p.ring);
        let Some(tall) = base_top_over_ground(ring, &p, h, ground) else {
            continue;
        };
        c.base_max = c.base_max.max(tall);
        if tall <= limit + BASE_TOLERANCE_M {
            continue;
        }
        let at = on_wall(ring, p.wall, (p.a + p.b) / 2.0);
        match &mut over {
            Some(o) if (o.0, o.1) == (p.ring, p.wall) => {
                if tall > o.3 {
                    (o.2, o.3) = (at, tall);
                }
            }
            _ => {
                if let Some(o) = over.replace((p.ring, p.wall, at, tall)) {
                    c.base_places.push((o.2, o.3, o.3 - limit));
                }
            }
        }
    }
    if let Some(o) = over {
        c.base_places.push((o.2, o.3, o.3 - limit));
    }
    c.base_over = c.base_places.len();
    c.base_over_buildings = usize::from(c.base_over > 0);
    for o in openings_of(&plans, h, windows) {
        let ring = ring_of(o.ring);
        let window = matches!(o.kind, OpeningKind::Window | OpeningKind::BasementWindow);
        if window {
            c.windows += 1;
        } else {
            c.doors += 1;
        }
        let Some(g) = ground_at_opening(ring, &o, ground) else {
            continue;
        };
        let under = g - o.bottom;
        if under > BURIED_M {
            if window {
                c.window_buried += 1;
            } else {
                c.door_buried += 1;
            }
            c.places
                .push((on_wall(ring, o.wall, (o.a + o.b) / 2.0), under, o.kind));
        }
    }
    c
}

/// How the houses are drawn for a measure: as both apps draw them, or as
/// an earlier rule did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HouseDrawing {
    /// Before spec 4.8.11 (`OCW_HOUSE_SITES=0`).
    Before,
    /// On their sites with one base up to the ground floor
    /// (`OCW_HOUSE_BASE_PER_SIDE=0`).
    OneBase,
    /// As drawn: the base per side.
    PerSide,
}

/// What a tile's houses are drawn from: its buildings, their looks and
/// sites, and the drawn ground.
pub fn with_tile_houses<R>(
    pkg: &ocw_world::WorldPackage,
    key: ocw_world::package::TileKey,
    junctions: Option<&crate::junction_mesh::PackageJunctions>,
    drawing: HouseDrawing,
    f: impl FnOnce(
        &[ocw_world::buildings::Building],
        &crate::houses::TileSpecs,
        &crate::package::TileGround,
    ) -> R,
) -> Option<R> {
    let tile = pkg.tiles.get(&key)?;
    let bs = pkg.buildings.as_ref()?.get(&key)?;
    if bs.is_empty() {
        return None;
    }
    let terrain = crate::package::drawn_terrain(pkg, key, tile, None, junctions);
    let ground = crate::package::TileGround::new(pkg, key, Some(&terrain));
    let roofs: Vec<_> = (0..bs.len()).map(|i| pkg.look.roof(key, i)).collect();
    let look = crate::house_style::HouseLook::default();
    let mut specs = if drawing == HouseDrawing::Before {
        crate::houses::house_specs(pkg, bs, &roofs, &look)
    } else {
        crate::package::tile_house_specs(pkg, key, bs, &roofs, &look, &ground)
    };
    for h in specs
        .specs
        .iter_mut()
        .chain(specs.parts.iter_mut().flatten())
    {
        h.footing.per_side = drawing == HouseDrawing::PerSide;
    }
    Some(f(bs, &specs, &ground))
}

/// Triangles of a tile's houses in their near, mid and far level.
pub fn tile_triangles(
    pkg: &ocw_world::WorldPackage,
    key: ocw_world::package::TileKey,
    junctions: Option<&crate::junction_mesh::PackageJunctions>,
    drawing: HouseDrawing,
) -> [usize; 3] {
    with_tile_houses(pkg, key, junctions, drawing, |bs, specs, _| {
        crate::houses::tile_houses(bs, specs, [0.0; 2], pkg.tile_size_m).triangles()
    })
    .unwrap_or_default()
}

/// The buried openings and the too tall bases of one package tile, its
/// houses drawn as `drawing`.
pub fn tile_buried(
    pkg: &ocw_world::WorldPackage,
    key: ocw_world::package::TileKey,
    junctions: Option<&crate::junction_mesh::PackageJunctions>,
    drawing: HouseDrawing,
) -> BuriedCount {
    with_tile_houses(pkg, key, junctions, drawing, |bs, specs, ground| {
        count_tile(bs, specs, ground)
    })
    .unwrap_or_default()
}

fn count_tile(
    bs: &[ocw_world::buildings::Building],
    specs: &crate::houses::TileSpecs,
    ground: &crate::package::TileGround,
) -> BuriedCount {
    let mut out = BuriedCount::default();
    let height = |x: f32, z: f32| ground.height(f64::from(x), f64::from(z)).map(|h| h as f32);
    let windows = &crate::house_style::STYLES.windows;
    for (j, b) in bs.iter().enumerate() {
        let parts = specs.parts.get(j).map(Vec::as_slice).unwrap_or(&[]);
        let whole = b.parts.cover && parts.len() == b.parts.list.len() && !parts.is_empty();
        if !whole {
            out.add(&count_buried(
                &b.outline,
                &b.holes,
                &specs.specs[j],
                windows,
                specs.site(j),
                &height,
            ));
        }
        for (k, (p, h)) in b.parts.list.iter().zip(parts).enumerate() {
            let mut c = count_buried(
                &p.outline,
                &p.holes,
                h,
                windows,
                specs.part_site(j, k),
                &height,
            );
            c.buildings = 0;
            out.add(&c);
        }
    }
    out
}

/// The world check (spec 4.8.11 (d)): the openings of every building of
/// `pkg` (or of `tiles`) and those under the drawn ground, and the plain
/// bases taller than a storey and the plinth, on all cores.
pub fn measure_package(
    pkg: &ocw_world::WorldPackage,
    tiles: Option<&std::collections::BTreeSet<ocw_world::package::TileKey>>,
    drawing: HouseDrawing,
) -> BuriedCount {
    let keys: Vec<ocw_world::package::TileKey> = pkg
        .buildings
        .as_ref()
        .map(|b| {
            b.keys()
                .filter(|k| tiles.is_none_or(|t| t.contains(k)))
                .copied()
                .collect()
        })
        .unwrap_or_default();
    let junctions = crate::junction_mesh::PackageJunctions::new(pkg);
    let workers = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(keys.len().max(1));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let mut out = BuriedCount::default();
    let parts: Vec<BuriedCount> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                s.spawn(|| {
                    let mut c = BuriedCount::default();
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(k) = keys.get(i) else { break };
                        c.add(&tile_buried(pkg, *k, junctions.as_ref(), drawing));
                    }
                    c
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap_or_default())
            .collect()
    });
    for p in &parts {
        out.add(p);
    }
    out.places
        .sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0[0].total_cmp(&b.0[0])));
    out.base_places
        .sort_by(|a, b| b.2.total_cmp(&a.2).then(a.0[0].total_cmp(&b.0[0])));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wall_ground_interpolates_and_spans() {
        let g = WallGround {
            len: 4.0,
            samples: vec![0.0, 1.0, 2.0, 3.0],
            ..Default::default()
        };
        assert_eq!(g.at(0.0), Some(0.0));
        assert_eq!(g.at(1.5), Some(1.0));
        assert_eq!(g.at(4.0), Some(3.0));
        assert_eq!(g.span(1.0, 3.0), Some((0.5, 2.5)));
    }

    fn slope(x: f32, z: f32) -> Option<f32> {
        // Falls 10 % to the south (+z).
        let _ = x;
        Some(100.0 - 0.1 * z)
    }

    #[test]
    fn the_wall_facing_the_road_is_found() {
        // A road along z = 20 (south of the house at z 0 – 8).
        let road = |p: [f32; 2]| {
            let d = (20.0 - p[1]).abs();
            (d < ROAD_REACH_M).then_some(([p[0], 20.0], (d - 3.0).max(0.0)))
        };
        let src = SiteSource {
            ground: &slope,
            road: &road,
        };
        let outline = [[0.0, 0.0], [12.0, 0.0], [12.0, 8.0], [0.0, 8.0]];
        // Counter-clockwise in (x, z) as the packages keep it: edge 2 (from
        // (12, 8) to (0, 8)) faces +z.
        let s = Site::measure(&outline, &[], &src).unwrap();
        assert_eq!(s.road_wall().map(|w| w.0), Some(2));
        assert!(s.low < s.mean && s.mean < s.high);
        // The ground in front of the south wall is the low one.
        let south = s.wall(0, 2).unwrap();
        assert!((south.at(6.0).unwrap() - (100.0 - 0.86)).abs() < 1e-3);
    }

    /// The door's ground is read the way the check reads an opening: the
    /// highest drawn ground across it, also a peak between the wall's
    /// samples; only for the door it was read for.
    #[test]
    fn the_door_reading_is_the_checks_reading() {
        let road = |_: [f32; 2]| None;
        // A spike 0.4 m high at x = 3.1, between the samples 2.75 and 3.25.
        let spike = |x: f32, _z: f32| Some(100.0 + (0.4 - 4.0 * (x - 3.1).abs()).max(0.0));
        let src = SiteSource {
            ground: &spike,
            road: &road,
        };
        let outline = [[0.0, 0.0], [12.0, 0.0], [12.0, 8.0], [0.0, 8.0]];
        let mut s = Site::measure(&outline, &[], &src).unwrap();
        let (_, hi) = s.wall(0, 0).unwrap().span(2.6, 3.6).unwrap();
        assert!(hi < 100.25, "the samples miss the spike: {hi}");
        let spot = DoorSpot {
            wall: 0,
            bay: 1,
            a: 2.6,
            b: 3.6,
        };
        s.read_door(&outline, spot, &spike);
        let o = Opening {
            kind: OpeningKind::Door,
            ring: 0,
            wall: 0,
            a: 2.6,
            b: 3.6,
            bottom: 0.0,
        };
        let check = ground_at_opening(&outline, &o, &spike).unwrap();
        assert_eq!(s.door_ground(0, 1), Some(check));
        assert!((check - 100.4).abs() < 1e-3, "{check}");
        assert_eq!(s.door_ground(0, 2), None);
        assert_eq!(s.door_ground(1, 1), None);
    }

    #[test]
    fn no_road_no_road_wall() {
        let road = |_: [f32; 2]| None;
        let src = SiteSource {
            ground: &slope,
            road: &road,
        };
        let s =
            Site::measure(&[[0.0, 0.0], [5.0, 0.0], [5.0, 5.0], [0.0, 5.0]], &[], &src).unwrap();
        assert_eq!(s.road_wall(), None);
    }

    /// A building on the package's border (no ground beyond it) still
    /// stands on its site: the missing samples take the wall's nearest
    /// ground (a regression: such a building fell back to the old drawing
    /// with its windows in the ground, Black Forest north).
    #[test]
    fn a_site_on_the_border_fills_in_the_missing_ground() {
        let road = |_: [f32; 2]| None;
        let edge = |x: f32, z: f32| (z >= 0.0).then(|| slope(x, z)).flatten();
        let src = SiteSource {
            ground: &edge,
            road: &road,
        };
        let s = Site::measure(&[[0.0, 0.2], [6.0, 0.2], [6.0, 6.0], [0.0, 6.0]], &[], &src)
            .expect("a site");
        // The wall along the border (edge 0, facing -z) has its ground.
        let w = s.wall(0, 0).unwrap();
        assert!(!w.samples.is_empty());
        assert!(w.samples.iter().all(|v| v.is_finite()));
        let none = |_: f32, _: f32| None;
        let src = SiteSource {
            ground: &none,
            road: &road,
        };
        assert!(Site::measure(&[[0.0, 0.0], [5.0, 0.0], [5.0, 5.0]], &[], &src).is_none());
    }

    /// A dip of the drawn ground between two of the wall's samples counts
    /// for the base on a steep site (worlds: up to 1.1 m, Andorra); on
    /// gentle ground nothing more is read.
    #[test]
    fn a_dip_between_the_samples_is_found_on_steep_sites() {
        let road = |_: [f32; 2]| None;
        let outline = [[0.0, 0.0], [12.0, 0.0], [12.0, 8.0], [0.0, 8.0]];
        let site = |grade: f32| {
            // A cleft 1 m deep at x = 3.0, between the samples 2.75 and 3.25.
            let dip =
                |x: f32, z: f32| Some(100.0 - grade * z - (1.0 - 5.0 * (x - 3.0).abs()).max(0.0));
            let src = SiteSource {
                ground: &dip,
                road: &road,
            };
            Site::measure(&outline, &[], &src).unwrap()
        };
        let steep = site(0.5);
        let g = steep.wall(0, 0).unwrap();
        let (lo, _) = g.span(2.5, 3.5).unwrap();
        assert!((lo - 100.3).abs() < 1e-3, "{lo}");
        assert!((g.lowest(2.5, 3.5).unwrap() - 99.3).abs() < 0.3);
        assert!(g.lowest(5.0, 8.0).unwrap() > 100.2);
        assert!(site(0.0).wall(0, 0).unwrap().dips.is_empty());
    }

    /// A bump of the ground a few centimetres too high for the storey does
    /// not lift one bay's base a storey out of its line (Andorra, above
    /// Avinguda Sant Antoni); a real rise does.
    #[test]
    fn a_small_bump_keeps_the_base_in_line() {
        let h = HouseSpec {
            ground_y: 110.0,
            wall_bottom: 90.0,
            storey_h: 3.0,
            footing: crate::house_style::Footing {
                per_side: true,
                ..Default::default()
            },
            ..crate::houses::tests::spec(ocw_world::buildings::RoofShape::Flat, 0.0)
        };
        // Five bays of 3 m, the third with its ground at `mid`.
        let down = |mid: f32| {
            let mut samples = vec![100.5; 30];
            samples[12..18].fill(mid);
            let g = WallGround {
                len: 15.0,
                samples,
                ..Default::default()
            };
            lower_storeys(&h, &g, 15.0, 5)
                .iter()
                .map(|l| l.down)
                .collect::<Vec<_>>()
        };
        assert_eq!(down(100.5), [3; 5]);
        assert_eq!(down(101.3), [3; 5], "a bump");
        assert_eq!(down(103.5), [3, 3, 2, 3, 3], "a rise");
    }

    #[test]
    fn runs_group_equal_bays() {
        let p = WallPlan {
            first: vec![0, 0, 1, 1, 0],
            ..Default::default()
        };
        assert_eq!(p.runs(), vec![(0, 2, 0), (2, 4, 1), (4, 5, 0)]);
    }
}
