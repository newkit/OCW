//! Bridges (spec §4.8.6): the structures the world builder plans for bridge
//! stretches of the road graph – OSM `bridge=*` ways, roads inside
//! `man_made=bridge` outlines and detected crossings of water or deep gaps
//! – and their geometry (deck, parapets or railings, piers, abutments,
//! arches, truss sides, a roof on covered bridges). Pure data and
//! geometry; the client colours the parts by material (`ocw-render`).
//!
//! Section `BRDG` (optional, readers that do not know it skip it):
//!
//! ```text
//! layout version: u32 (1)
//! tile count: u32, then per tile:
//!   tile x, z: i32 i32   bridge count: u32, then per bridge:
//!     edge id: u64   osm way: i64
//!     structure, material, source, railing: u8 × 4
//!     width, deck thickness: f32 f32
//!     point count: u32, points (deck top centreline): [f32; 3]
//!     abutment foot at start and end: f32 f32
//!     pier count: u32, per pier: along (m), foot y: f32 f32
//!     arch count: u32, per arch: from, to (m), spring y, crown y: f32 × 4
//! ```
//!
//! Section `BRRL` (optional, decision 2026-12-20; only the bridges whose
//! railings the builder cut back at a junction, [`crate::bridge_clip`];
//! readers that do not know it draw both railings full length):
//!
//! ```text
//! layout version: u32 (1)
//! record count: u32, then per record:
//!   tile x, z: i32 i32   bridge index in the tile's BRDG list: u32
//!   per side (left, right): run count u32, runs (from, to m): [f32; 2]
//! ```
//!
//! Section `BRSD` (optional; only the bridges beside another way on the
//! same deck or one touching it, [`crate::bridge_clip`]; readers that do
//! not know it draw the runs of `BRRL` and both decks whole):
//!
//! ```text
//! layout version: u32 (1)
//! record count: u32, then per record:
//!   tile x, z: i32 i32   bridge index in the tile's BRDG list: u32
//!   barrier count: u32, per barrier:
//!     side (0 left, 1 right), railing: u8 u8
//!     point count: u32, points (along, from the centre line; m): [f32; 2]
//!   per side: point count u32, points (along, deck beyond the
//!     carriageway; m): [f32; 2]
//! ```

use std::collections::BTreeMap;

use crate::graph::EdgeId;
use crate::package::{Bytes, TileKey, WorldPackage};

pub const BRIDGES_TAG: &[u8; 4] = b"BRDG";
const BRIDGES_VERSION: u32 = 1;
pub const BRIDGE_RAILS_TAG: &[u8; 4] = b"BRRL";
const BRIDGE_RAILS_VERSION: u32 = 1;
pub const BRIDGE_SIDES_TAG: &[u8; 4] = b"BRSD";
const BRIDGE_SIDES_VERSION: u32 = 1;

/// How a bridge carries its deck.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BridgeStructure {
    /// Beam or slab on piers (most concrete and steel road bridges).
    Beam,
    /// Masonry or concrete arches under the deck.
    Arch,
    /// A steel or wooden truss on both sides.
    Truss,
    /// A suspension or cable-stayed bridge: towers and cables.
    Suspension,
    /// A covered (roofed) wooden bridge.
    Covered,
}

/// What a bridge is built of (OSM `bridge:material`, else by structure and
/// road class).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BridgeMaterial {
    Concrete,
    Stone,
    Steel,
    Wood,
}

/// Why the builder made a bridge here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BridgeSource {
    /// OSM `bridge=*` on the way.
    Tagged,
    /// Inside a `man_made=bridge` outline.
    Outline,
    /// Detected: an untagged road over water.
    Water,
    /// Detected: an untagged road high over a gap or valley.
    Gap,
}

/// The edges of the deck.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Railing {
    /// Solid parapet walls (stone, concrete).
    Parapet,
    /// Posts and rails (steel, wood; paths and cycle bridges).
    Rail,
}

macro_rules! codes {
    ($t:ty, [$($v:ident),*]) => {
        impl $t {
            pub const ALL: &'static [$t] = &[$(<$t>::$v),*];
            pub fn code(self) -> u8 {
                Self::ALL.iter().position(|v| *v == self).expect("listed") as u8
            }
            pub fn from_code(c: u8) -> Option<Self> {
                Self::ALL.get(usize::from(c)).copied()
            }
        }
    };
}
codes!(BridgeStructure, [Beam, Arch, Truss, Suspension, Covered]);
codes!(BridgeMaterial, [Concrete, Stone, Steel, Wood]);
codes!(BridgeSource, [Tagged, Outline, Water, Gap]);
codes!(Railing, [Parapet, Rail]);

/// A pier under the deck.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pier {
    /// Metres along the deck from its start.
    pub along_m: f32,
    /// Height of its foot (the ground or river bed).
    pub foot_y: f32,
}

/// One arch under the deck, between two supports.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Arch {
    pub from_m: f32,
    pub to_m: f32,
    /// Height of the arch at its ends (springing) and its top (crown).
    pub spring_y: f32,
    pub crown_y: f32,
}

impl Arch {
    /// The underside's height at `u` (0: `from_m`, 1: `to_m`): a half
    /// ellipse from the springing to the crown, as drawn.
    pub fn underside_y(&self, u: f32) -> f32 {
        self.spring_y
            + (self.crown_y - self.spring_y) * (1.0 - (2.0 * u - 1.0).powi(2)).max(0.0).sqrt()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Bridge {
    /// The (first) road edge the bridge carries.
    pub edge: EdgeId,
    pub osm_way: i64,
    pub structure: BridgeStructure,
    pub material: BridgeMaterial,
    pub source: BridgeSource,
    pub railing: Railing,
    /// Width of the carriageway on it (the deck is wider by its kerbs).
    pub width_m: f32,
    /// Deck thickness under the road surface.
    pub deck_m: f32,
    /// Deck top centreline (the road surface), package metres.
    pub points: Vec<[f32; 3]>,
    /// Foot heights of the abutments at the start and the end.
    pub abutment_foot_y: [f32; 2],
    pub piers: Vec<Pier>,
    pub arches: Vec<Arch>,
    /// Where the railings stand, per side (left, right of the deck's
    /// direction): runs `[from, to]` in metres along the deck (section
    /// `BRRL`; `None`: both full length). The builder cuts them back where
    /// they would enter another road's carriageway or a junction surface
    /// (decision 2026-12-20: no wall, railing or pillar on a road surface;
    /// [`crate::bridge_clip`]).
    pub rails: Option<RailRuns>,
    /// What is different where another way runs beside this one (section
    /// `BRSD`).
    pub sides: BridgeSides,
}

/// A bridge's sides where another way runs beside it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BridgeSides {
    /// The barriers standing in the free strip between the two ways: a
    /// side with one has these instead of its runs ([`Bridge::rails`]).
    pub barriers: Vec<StripBarrier>,
    /// Per side how far the deck reaches beyond the carriageway (points:
    /// along, metres; empty: [`KERB_M`] all along): the smaller bridge's
    /// deck ends where the bigger one's begins.
    pub reach: [Vec<[f32; 2]>; 2],
}

/// A barrier in the free strip between a bridge's way and the one beside
/// it.
#[derive(Debug, Clone, PartialEq)]
pub struct StripBarrier {
    /// 0: left, 1: right of the deck's direction.
    pub side: u8,
    pub railing: Railing,
    /// Its line: metres along the deck, metres from the centre line
    /// outwards.
    pub pts: Vec<[f32; 2]>,
}

impl StripBarrier {
    /// The pieces of it that stand where `free` ([along, from the centre
    /// line]; asked every `step` metres), without the ones under `least`.
    pub fn parts(&self, step: f32, least: f32, free: impl Fn([f32; 2]) -> bool) -> Vec<Self> {
        let (Some(first), Some(last)) = (self.pts.first(), self.pts.last()) else {
            return Vec::new();
        };
        let (from, to) = (first[0], last[0]);
        let at = |s: f32| [s, interpolate(&self.pts, s).unwrap_or(0.0)];
        let n = ((to - from) / step).ceil().max(1.0) as usize;
        let places: Vec<f32> = (0..=n)
            .map(|k| from + (to - from) * k as f32 / n as f32)
            .collect();
        if places.iter().all(|&s| free(at(s))) {
            return vec![self.clone()];
        }
        let mut out = Vec::new();
        for run in places.split(|&s| !free(at(s))) {
            let (Some(&a), Some(&b)) = (run.first(), run.last()) else {
                continue;
            };
            if b - a < least {
                continue;
            }
            let inner = self.pts.iter().copied();
            let inner = inner.filter(|p| p[0] > a + 1e-3 && p[0] < b - 1e-3);
            let pts = std::iter::once(at(a)).chain(inner).chain([at(b)]);
            out.push(Self {
                pts: pts.collect(),
                ..self.clone()
            });
        }
        out
    }
}

/// One barrier of a bridge as it stands ([`Bridge::barriers`]).
#[derive(Debug, Clone, PartialEq)]
pub struct Barrier {
    pub railing: Railing,
    /// Metres along the deck, metres right (negative: left) of the centre
    /// line.
    pub pts: Vec<[f32; 2]>,
}

impl Barrier {
    pub fn from_m(&self) -> f32 {
        self.pts.first().map_or(0.0, |p| p[0])
    }

    pub fn to_m(&self) -> f32 {
        self.pts.last().map_or(0.0, |p| p[0])
    }

    /// Metres right of the deck's centre line at `along`.
    pub fn off_at(&self, along: f32) -> f32 {
        interpolate(&self.pts, along).unwrap_or(0.0)
    }
}

/// The value at `x` of the line through `pts` (x growing), level beyond
/// its ends.
fn interpolate(pts: &[[f32; 2]], x: f32) -> Option<f32> {
    let (first, last) = (pts.first()?, pts.last()?);
    if x <= first[0] {
        return Some(first[1]);
    }
    let k = pts.iter().position(|p| p[0] >= x);
    Some(k.map_or(last[1], |k| {
        let (a, b) = (pts[k - 1], pts[k]);
        a[1] + (b[1] - a[1]) * ((x - a[0]) / (b[0] - a[0]).max(1e-6))
    }))
}

/// Half the width of a railing of kind `r`, and its line's inset from the
/// deck's edge where nothing else is beside it (m).
pub fn railing_half_and_inset(r: Railing) -> (f32, f32) {
    match r {
        Railing::Parapet => (PARAPET_T_M / 2.0, PARAPET_T_M / 2.0),
        Railing::Rail => (0.05, 0.1),
    }
}

impl Bridge {
    /// The railing runs of `side` (0: left, 1: right of the deck's
    /// direction) in metres along the deck (none on a side with a barrier in
    /// the strip beside another way, [`Self::barriers`]).
    pub fn rail_runs(&self, side: usize) -> Vec<[f32; 2]> {
        if self.sides.barriers.iter().any(|b| b.side as usize == side) {
            return Vec::new();
        }
        match &self.rails {
            Some(r) => r[side.min(1)].clone(),
            None => vec![[0.0, self.length_m()]],
        }
    }

    /// The point `off` metres right (negative: left) of the deck's centre
    /// line at `along` metres, at the deck top's height: between the
    /// points' cross-section frames ([`frame`]), as the railings are drawn.
    pub fn side_point(&self, along: f32, off: f32) -> [f32; 3] {
        let n = self.points.len();
        let at = |i: usize| side_at(&self.points, i, off);
        if n < 2 {
            return self.points.first().copied().unwrap_or_default();
        }
        let mut walked = 0.0;
        for i in 0..n - 1 {
            let (a, b) = (self.points[i], self.points[i + 1]);
            let len = (b[0] - a[0]).hypot(b[2] - a[2]);
            if walked + len >= along || i == n - 2 {
                let t = if len > 1e-6 {
                    ((along - walked) / len).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let (p, q) = (at(i), at(i + 1));
                return add(p, scale(sub(q, p), t));
            }
            walked += len;
        }
        at(n - 1)
    }

    /// The railing's centre line of `side` (0: left, 1: right) `inset`
    /// metres inside the deck's edge, one polyline per run (the deck's
    /// points within it and its ends), at the deck top's height.
    pub fn rail_lines(&self, side: usize, inset: f32) -> Vec<Vec<[f32; 3]>> {
        let n = self.points.len();
        if n < 2 {
            return Vec::new();
        }
        let sign = if side == 0 { -1.0 } else { 1.0 };
        let off = sign * (self.width_m / 2.0 + KERB_M - inset);
        let mut along = vec![0.0f32; n];
        for i in 1..n {
            let (p, q) = (self.points[i - 1], self.points[i]);
            along[i] = along[i - 1] + (q[0] - p[0]).hypot(q[2] - p[2]);
        }
        let mut out = Vec::new();
        for [from, to] in self.rail_runs(side) {
            if to - from < 1e-3 {
                continue;
            }
            let mut line = vec![self.side_point(from, off)];
            for (i, &a) in along.iter().enumerate() {
                if a > from + 1e-3 && a < to - 1e-3 {
                    line.push(side_at(&self.points, i, off));
                }
            }
            line.push(self.side_point(to, off));
            out.push(line);
        }
        out
    }

    /// The parapets and railings of `side` (0: left, 1: right) as they
    /// stand: its runs on the deck's edge, or the barriers in the strip
    /// beside another way.
    pub fn barriers(&self, side: usize) -> Vec<Barrier> {
        let sign = if side == 0 { -1.0 } else { 1.0 };
        let (_, inset) = railing_half_and_inset(self.railing);
        let off = sign * (self.width_m / 2.0 + KERB_M - inset);
        let runs = self.rail_runs(side).into_iter().map(|[a, b]| Barrier {
            railing: self.railing,
            pts: vec![[a, off], [b, off]],
        });
        let strips = self.sides.barriers.iter();
        let strips = strips.filter(|b| usize::from(b.side) == side).map(|b| {
            let pts = b.pts.iter().map(|p| [p[0], sign * p[1]]).collect();
            Barrier {
                railing: b.railing,
                pts,
            }
        });
        runs.chain(strips)
            .filter(|b| b.to_m() - b.from_m() >= 1e-3)
            .collect()
    }

    /// The centre line of `barrier` at the deck top's height: its points
    /// and the deck's between its ends.
    pub fn barrier_line(&self, barrier: &Barrier) -> Vec<[f32; 3]> {
        let (from, to) = (barrier.from_m(), barrier.to_m());
        let mut at: Vec<(f32, Option<usize>)> = vec![];
        let mut walked = 0.0;
        for i in 0..self.points.len() {
            if i > 0 {
                let (p, q) = (self.points[i - 1], self.points[i]);
                walked += (q[0] - p[0]).hypot(q[2] - p[2]);
            }
            if walked > from + 1e-3 && walked < to - 1e-3 {
                at.push((walked, Some(i)));
            }
        }
        for p in &barrier.pts {
            if at.iter().all(|a| (a.0 - p[0]).abs() > 1e-3) {
                at.push((p[0], None));
            }
        }
        at.sort_by(|a, b| a.0.total_cmp(&b.0));
        at.into_iter()
            .map(|(s, i)| {
                let off = barrier.off_at(s);
                match i {
                    Some(i) => side_at(&self.points, i, off),
                    None => self.side_point(s, off),
                }
            })
            .collect()
    }

    /// Metres along the deck of its bends sharper than 30°: a railing has a
    /// post there.
    fn corners(&self) -> Vec<f32> {
        let mut out = Vec::new();
        let mut walked = 0.0;
        for i in 1..self.points.len().max(1) - 1 {
            let (p, q) = (self.points[i - 1], self.points[i]);
            walked += (q[0] - p[0]).hypot(q[2] - p[2]);
            if let Some((a, b)) = directions(&self.points, i)
                && dot(a, b) < CREASE_COS
            {
                out.push(walked);
            }
        }
        out
    }

    /// The posts of a railing from `from` to `to` metres along the deck: at
    /// its ends, at every corner between them and at most 2 m apart.
    pub fn post_places(&self, from: f32, to: f32) -> Vec<f32> {
        let mut out = vec![from];
        let mut a = from;
        let corners = self.corners();
        let mut stops: Vec<f32> = corners
            .into_iter()
            .filter(|c| *c > from + 0.3 && *c < to - 0.3)
            .collect();
        stops.push(to);
        for c in stops {
            let n = ((c - a) / 2.0).ceil().max(1.0) as usize;
            out.extend((1..=n).map(|k| a + (c - a) * k as f32 / n as f32));
            a = c;
        }
        out
    }

    /// How far the deck reaches beyond the carriageway on `side` at `along`
    /// metres (m).
    pub fn reach_at(&self, side: usize, along: f32) -> f32 {
        interpolate(&self.sides.reach[side.min(1)], along).unwrap_or(KERB_M)
    }

    /// Whether the courses of its deck sides and parapets lie level (cut
    /// stone, as in the arch walls and piers under them) instead of
    /// following the deck's slope (formwork, beams and boards).
    pub fn level_courses(&self) -> bool {
        self.material == BridgeMaterial::Stone
    }

    /// Length along the deck (horizontal).
    pub fn length_m(&self) -> f32 {
        self.points
            .windows(2)
            .map(|w| (w[1][0] - w[0][0]).hypot(w[1][2] - w[0][2]))
            .sum()
    }

    /// Deck top centre at `along` metres (clamped), and the horizontal
    /// direction there.
    pub fn at(&self, along: f32) -> ([f32; 3], [f32; 2]) {
        let mut walked = 0.0;
        for w in self.points.windows(2) {
            let (a, b) = (w[0], w[1]);
            let len = (b[0] - a[0]).hypot(b[2] - a[2]);
            if len < 1e-6 {
                continue;
            }
            if walked + len >= along {
                let t = ((along - walked) / len).clamp(0.0, 1.0);
                let p = [
                    a[0] + (b[0] - a[0]) * t,
                    a[1] + (b[1] - a[1]) * t,
                    a[2] + (b[2] - a[2]) * t,
                ];
                return (p, [(b[0] - a[0]) / len, (b[2] - a[2]) / len]);
            }
            walked += len;
        }
        let n = self.points.len();
        let (a, b) = (self.points[n.saturating_sub(2)], self.points[n - 1]);
        let len = (b[0] - a[0]).hypot(b[2] - a[2]).max(1e-6);
        (b, [(b[0] - a[0]) / len, (b[2] - a[2]) / len])
    }

    /// Distance of `(x, z)` from the deck centreline in the horizontal and
    /// the deck height at its foot point.
    pub fn deck_near(&self, x: f32, z: f32) -> Option<(f32, f32)> {
        let mut best: Option<(f32, f32)> = None;
        for w in self.points.windows(2) {
            let (a, b) = (w[0], w[1]);
            let (dx, dz) = (b[0] - a[0], b[2] - a[2]);
            let l2 = dx * dx + dz * dz;
            let t = if l2 > 0.0 {
                (((x - a[0]) * dx + (z - a[2]) * dz) / l2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let d = (x - a[0] - dx * t).hypot(z - a[2] - dz * t);
            if best.is_none_or(|(bd, _)| d < bd) {
                best = Some((d, a[1] + (b[1] - a[1]) * t));
            }
        }
        best
    }
}

/// Bridges by tile (the tile of the deck's middle point).
pub type Bridges = BTreeMap<TileKey, Vec<Bridge>>;

/// The bridges whose decks may reach into tile `key`: those of its tile and
/// the eight around it (a bridge belongs to the tile of its middle).
pub fn bridges_near(pkg: &WorldPackage, key: TileKey) -> Vec<&Bridge> {
    let Some(t) = &pkg.bridges else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for dz in -1..=1 {
        for dx in -1..=1 {
            if let Some(v) = t.get(&TileKey {
                x: key.x + dx,
                z: key.z + dz,
            }) {
                out.extend(v.iter());
            }
        }
    }
    out
}

pub fn write_bridges(t: &Bridges, b: &mut Vec<u8>) {
    b.extend(BRIDGES_VERSION.to_le_bytes());
    b.extend((t.len() as u32).to_le_bytes());
    for (key, list) in t {
        b.extend(key.x.to_le_bytes());
        b.extend(key.z.to_le_bytes());
        b.extend((list.len() as u32).to_le_bytes());
        for br in list {
            b.extend(br.edge.0.to_le_bytes());
            b.extend(br.osm_way.to_le_bytes());
            b.extend([
                br.structure.code(),
                br.material.code(),
                br.source.code(),
                br.railing.code(),
            ]);
            b.extend(br.width_m.to_le_bytes());
            b.extend(br.deck_m.to_le_bytes());
            b.extend((br.points.len() as u32).to_le_bytes());
            for p in &br.points {
                for c in p {
                    b.extend(c.to_le_bytes());
                }
            }
            for y in br.abutment_foot_y {
                b.extend(y.to_le_bytes());
            }
            b.extend((br.piers.len() as u32).to_le_bytes());
            for p in &br.piers {
                b.extend(p.along_m.to_le_bytes());
                b.extend(p.foot_y.to_le_bytes());
            }
            b.extend((br.arches.len() as u32).to_le_bytes());
            for a in &br.arches {
                for v in [a.from_m, a.to_m, a.spring_y, a.crown_y] {
                    b.extend(v.to_le_bytes());
                }
            }
        }
    }
}

pub fn read_bridges(bytes: &[u8]) -> Result<Bridges, String> {
    let mut r = Bytes::new(bytes);
    let version = r.u32()?;
    if version != BRIDGES_VERSION {
        return Err(format!("bridges layout {version} is not supported"));
    }
    let mut out = Bridges::new();
    for _ in 0..r.u32()? {
        let key = TileKey {
            x: r.i32()?,
            z: r.i32()?,
        };
        let n = r.u32()?;
        let mut list = Vec::with_capacity(n.min(1 << 12) as usize);
        for _ in 0..n {
            let edge = EdgeId(r.u64()?);
            let osm_way = r.i64()?;
            let codes: [u8; 4] = r.arr()?;
            let bad = |what: &str, c: u8| format!("unknown bridge {what} {c}");
            let structure =
                BridgeStructure::from_code(codes[0]).ok_or_else(|| bad("structure", codes[0]))?;
            let material =
                BridgeMaterial::from_code(codes[1]).ok_or_else(|| bad("material", codes[1]))?;
            let source =
                BridgeSource::from_code(codes[2]).ok_or_else(|| bad("source", codes[2]))?;
            let railing = Railing::from_code(codes[3]).ok_or_else(|| bad("railing", codes[3]))?;
            let (width_m, deck_m) = (r.f32()?, r.f32()?);
            let np = r.u32()?;
            let points = (0..np)
                .map(|_| Ok([r.f32()?, r.f32()?, r.f32()?]))
                .collect::<Result<Vec<_>, String>>()?;
            if points.len() < 2 {
                return Err("bridge with fewer than two points".into());
            }
            let points = without_doubles(points);
            let abutment_foot_y = [r.f32()?, r.f32()?];
            let piers = (0..r.u32()?)
                .map(|_| {
                    Ok(Pier {
                        along_m: r.f32()?,
                        foot_y: r.f32()?,
                    })
                })
                .collect::<Result<Vec<_>, String>>()?;
            let arches = (0..r.u32()?)
                .map(|_| {
                    Ok(Arch {
                        from_m: r.f32()?,
                        to_m: r.f32()?,
                        spring_y: r.f32()?,
                        crown_y: r.f32()?,
                    })
                })
                .collect::<Result<Vec<_>, String>>()?;
            list.push(Bridge {
                edge,
                osm_way,
                structure,
                material,
                source,
                railing,
                width_m,
                deck_m,
                points,
                abutment_foot_y,
                piers,
                arches,
                rails: None,
                sides: BridgeSides::default(),
            });
        }
        out.insert(key, list);
    }
    r.finish("bridges section")?;
    Ok(out)
}

/// The cut railings of section `BRRL`: tile, index in the tile's list and
/// the runs per side.
pub type BridgeRailRecords = Vec<(TileKey, u32, RailRuns)>;

/// A bridge's railing runs per side (left, right), metres along the deck.
pub type RailRuns = [Vec<[f32; 2]>; 2];

/// Writes section `BRRL` for the bridges with cut railings; `false` (and
/// nothing written) when every railing runs full length.
pub fn write_bridge_rails(t: &Bridges, b: &mut Vec<u8>) -> bool {
    let records: Vec<(TileKey, u32, &RailRuns)> = t
        .iter()
        .flat_map(|(key, list)| {
            list.iter()
                .enumerate()
                .filter_map(move |(i, br)| br.rails.as_ref().map(|r| (*key, i as u32, r)))
        })
        .collect();
    if records.is_empty() {
        return false;
    }
    b.extend(BRIDGE_RAILS_VERSION.to_le_bytes());
    b.extend((records.len() as u32).to_le_bytes());
    for (key, i, rails) in records {
        b.extend(key.x.to_le_bytes());
        b.extend(key.z.to_le_bytes());
        b.extend(i.to_le_bytes());
        for runs in rails {
            b.extend((runs.len() as u32).to_le_bytes());
            for r in runs {
                b.extend(r[0].to_le_bytes());
                b.extend(r[1].to_le_bytes());
            }
        }
    }
    true
}

pub fn read_bridge_rails(bytes: &[u8]) -> Result<BridgeRailRecords, String> {
    let mut r = Bytes::new(bytes);
    let version = r.u32()?;
    if version != BRIDGE_RAILS_VERSION {
        return Err(format!("bridge railings layout {version} is not supported"));
    }
    let n = r.u32()?;
    let mut out = Vec::with_capacity(n.min(1 << 16) as usize);
    for _ in 0..n {
        let key = TileKey {
            x: r.i32()?,
            z: r.i32()?,
        };
        let i = r.u32()?;
        let mut side = || -> Result<Vec<[f32; 2]>, String> {
            (0..r.u32()?)
                .map(|_| Ok([r.f32()?, r.f32()?]))
                .collect::<Result<Vec<_>, String>>()
        };
        let left = side()?;
        let right = side()?;
        out.push((key, i, [left, right]));
    }
    r.finish("bridge railings section")?;
    Ok(out)
}

/// Puts the runs of section `BRRL` on their bridges (records of tiles or
/// bridges that are not there are left out).
pub fn apply_bridge_rails(t: &mut Bridges, records: BridgeRailRecords) {
    for (key, i, rails) in records {
        if let Some(b) = t.get_mut(&key).and_then(|l| l.get_mut(i as usize)) {
            b.rails = Some(rails);
        }
    }
}

/// Two points of a deck nearer than this are one (m).
const DOUBLE_M: f32 = 0.05;

/// `points` without the ones lying on the one before (a corner of the road
/// a few millimetres off its 5 m rhythm was stored twice: its sections stood
/// square to both roads instead of on the bisector); the ends stay.
pub fn without_doubles(points: Vec<[f32; 3]>) -> Vec<[f32; 3]> {
    let near = |a: &[f32; 3], b: &[f32; 3]| (a[0] - b[0]).hypot(a[2] - b[2]) < DOUBLE_M;
    let mut out: Vec<[f32; 3]> = Vec::with_capacity(points.len());
    let n = points.len();
    for (i, p) in points.into_iter().enumerate() {
        if out.last().is_none_or(|q| !near(q, &p)) {
            out.push(p);
        } else if i == n - 1 && out.len() > 1 {
            *out.last_mut().expect("checked") = p;
        } else if i == n - 1 {
            out.push(p);
        }
    }
    out
}

/// A record of section `BRSD`: tile, index in the tile's list, the sides.
pub type BridgeSideRecords = Vec<(TileKey, u32, BridgeSides)>;

fn write_line(pts: &[[f32; 2]], b: &mut Vec<u8>) {
    b.extend((pts.len() as u32).to_le_bytes());
    for v in pts.iter().flatten() {
        b.extend(v.to_le_bytes());
    }
}

/// Writes section `BRSD` for the bridges beside other ways; `false` (and
/// nothing written) without any.
pub fn write_bridge_sides(t: &Bridges, b: &mut Vec<u8>) -> bool {
    let records: Vec<(&TileKey, usize, &BridgeSides)> = t
        .iter()
        .flat_map(|(key, l)| l.iter().enumerate().map(move |(i, b)| (key, i, &b.sides)))
        .filter(|r| *r.2 != BridgeSides::default())
        .collect();
    if records.is_empty() {
        return false;
    }
    b.extend(BRIDGE_SIDES_VERSION.to_le_bytes());
    b.extend((records.len() as u32).to_le_bytes());
    for (key, i, s) in records {
        b.extend(key.x.to_le_bytes());
        b.extend(key.z.to_le_bytes());
        b.extend((i as u32).to_le_bytes());
        b.extend((s.barriers.len() as u32).to_le_bytes());
        for r in &s.barriers {
            b.extend([r.side, r.railing.code()]);
            write_line(&r.pts, b);
        }
        for l in &s.reach {
            write_line(l, b);
        }
    }
    true
}

pub fn read_bridge_sides(bytes: &[u8]) -> Result<BridgeSideRecords, String> {
    let mut r = Bytes::new(bytes);
    let version = r.u32()?;
    if version != BRIDGE_SIDES_VERSION {
        return Err(format!("bridge sides layout {version} is not supported"));
    }
    let line = |r: &mut Bytes| -> Result<Vec<[f32; 2]>, String> {
        let pts = (0..r.u32()?)
            .map(|_| Ok([r.f32()?, r.f32()?]))
            .collect::<Result<Vec<_>, String>>()?;
        let ok = pts.iter().flatten().all(|v| v.is_finite())
            && pts.windows(2).all(|w| w[1][0] >= w[0][0]);
        ok.then_some(pts).ok_or("bridge sides: a bad line".into())
    };
    let n = r.u32()?;
    let mut out = Vec::with_capacity(n.min(1 << 16) as usize);
    for _ in 0..n {
        let key = TileKey {
            x: r.i32()?,
            z: r.i32()?,
        };
        let i = r.u32()?;
        let mut s = BridgeSides::default();
        for _ in 0..r.u32()? {
            let [side, code]: [u8; 2] = r.arr()?;
            let railing =
                Railing::from_code(code).ok_or_else(|| format!("unknown bridge railing {code}"))?;
            s.barriers.push(StripBarrier {
                side: side.min(1),
                railing,
                pts: line(&mut r)?,
            });
        }
        s.reach = [line(&mut r)?, line(&mut r)?];
        out.push((key, i, s));
    }
    r.finish("bridge sides section")?;
    Ok(out)
}

/// Puts the records of section `BRSD` on their bridges (those of tiles or
/// bridges that are not there are left out).
pub fn apply_bridge_sides(t: &mut Bridges, records: BridgeSideRecords) {
    for (key, i, s) in records {
        if let Some(b) = t.get_mut(&key).and_then(|l| l.get_mut(i as usize)) {
            b.sides = s;
        }
    }
}

// --- Geometry ---------------------------------------------------------------

/// The parts of a bridge, for colours (`ocw-render`); what a face is in
/// detail: [`BridgePiece`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BridgePart {
    /// Deck top beside the road, kerbs, sides and underside.
    Deck,
    /// Parapet walls, rails and posts.
    Railing,
    Pier,
    Abutment,
    /// Arch spandrels and the arch underside.
    Arch,
    /// Truss members, towers and cables.
    Frame,
    Roof,
}

/// What a face of a bridge is, for its texture (spec 4.8.6 *Texture
/// coordinates*). Every vertex of a [`BridgeMesh`] names its piece; the
/// comments say how its coordinates (u, v), both in metres, run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum BridgePiece {
    /// The deck's top beside and under the road: u along the bridge's
    /// centre line, v across from it.
    DeckTop,
    /// The deck's sides: u along that side's own edge; v up from the deck's
    /// bottom edge, on a stone bridge ([`Bridge::level_courses`]) the
    /// package height.
    DeckSide,
    /// The faces at the deck's two ends: u goes on round the corner from
    /// the left side, v as on the sides.
    DeckEnd,
    /// The deck's underside, as [`Self::DeckTop`].
    Underside,
    /// A solid parapet. Its sides: u along, starting as the deck's side
    /// does there, v up from its foot (stone: the package height); its top:
    /// u along, v across.
    Parapet,
    /// A thin rail: u along it, v around it.
    Rail,
    /// A railing's post: u up along it, v around it.
    Post,
    /// Piers and abutments: u around them, v the package height; their
    /// tops and bottoms: along and across the bridge.
    Pier,
    Abutment,
    /// An arch's side walls: u as the deck's side above, v the package
    /// height.
    ArchWall,
    /// An arch's underside: u across the bridge, v along the arch.
    ArchUnderside,
    /// Truss chords, posts and diagonals: u along the member, v around it.
    Truss,
    /// A suspension bridge's towers: u up along them, v around them.
    Tower,
    /// Its main cables and hangers: u along, v around.
    Cable,
    /// A covered bridge's board walls: u along the bridge, v up.
    Boards,
    /// Its posts: u up along them, v around them.
    CoveredPost,
    /// Its roof, from above and below: u along the eave, v up the slope.
    Roof,
}

impl BridgePiece {
    pub const ALL: &'static [Self] = &[
        Self::DeckTop,
        Self::DeckSide,
        Self::DeckEnd,
        Self::Underside,
        Self::Parapet,
        Self::Rail,
        Self::Post,
        Self::Pier,
        Self::Abutment,
        Self::ArchWall,
        Self::ArchUnderside,
        Self::Truss,
        Self::Tower,
        Self::Cable,
        Self::Boards,
        Self::CoveredPost,
        Self::Roof,
    ];

    /// The part it belongs to (its colour without textures).
    pub fn part(self) -> BridgePart {
        match self {
            Self::DeckTop | Self::DeckSide | Self::DeckEnd | Self::Underside => BridgePart::Deck,
            Self::Parapet | Self::Rail | Self::Post | Self::Boards => BridgePart::Railing,
            Self::Pier => BridgePart::Pier,
            Self::Abutment => BridgePart::Abutment,
            Self::ArchWall | Self::ArchUnderside => BridgePart::Arch,
            Self::Truss | Self::Tower | Self::Cable | Self::CoveredPost => BridgePart::Frame,
            Self::Roof => BridgePart::Roof,
        }
    }

    /// The material this piece is made of on a bridge the map gives
    /// `bridge` ([`Bridge::material`]): the bridge's own, except thin rails
    /// and cables, which nobody builds of concrete or stone, and the massive
    /// piers and abutments of steel and wooden bridges (concrete). A
    /// [`Self::Roof`] is wood here and takes the region's roof covering
    /// where there is one.
    pub fn material(self, bridge: BridgeMaterial) -> BridgeMaterial {
        use BridgeMaterial::{Concrete, Steel, Stone, Wood};
        match (self, bridge) {
            (Self::Rail | Self::Post | Self::Truss, Concrete | Stone) => Steel,
            (Self::Tower, Concrete) => Steel,
            (Self::Cable, _) => Steel,
            // A block of 1.4 m and one in the ground: never timber or
            // steel sheet.
            (Self::Pier | Self::Abutment, Steel | Wood) => Concrete,
            (Self::Boards | Self::CoveredPost, Concrete | Stone) => Wood,
            (Self::Roof, _) => Wood,
            _ => bridge,
        }
    }
}

/// Triangles of a bridge: per vertex its position, normal, texture
/// coordinates in metres (one unit = 1 m), part and piece. Neighbouring
/// faces share their vertices where normal and coordinates are the same.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BridgeMesh {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub parts: Vec<BridgePart>,
    pub pieces: Vec<BridgePiece>,
    /// Metres from the edge of its piece that is set off: a deck side's
    /// bottom, an arch's line (square to it), a parapet's top; [`NO_EDGE`]
    /// on all other pieces.
    pub edges: Vec<f32>,
    pub indices: Vec<u32>,
}

/// A vertex of a piece without a set-off edge ([`BridgeMesh::edges`]).
pub const NO_EDGE: f32 = -1.0;

/// Kerb beyond the carriageway on each side of the deck (m).
pub const KERB_M: f32 = 0.6;
/// The deck top lies this far below the road strip (which is drawn 2 cm
/// above the road height), so the strip stays visible on it.
pub const DECK_TOP_BELOW_M: f32 = 0.01;
pub const PARAPET_H_M: f32 = 0.9;
pub const PARAPET_T_M: f32 = 0.35;
pub const RAIL_H_M: f32 = 1.1;
/// Piers and abutments reach this far into the ground.
pub const FOUNDATION_M: f32 = 0.6;

/// An abutment reaches this far under the deck and beyond its end (m) …
pub const ABUTMENT_ALONG_M: [f32; 2] = [1.2, 1.0];
/// … and this far beyond the carriageway on both sides (m).
pub const ABUTMENT_HALF_MORE_M: f32 = KERB_M + 0.3;

type V3 = [f32; 3];

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn scale(a: V3, s: f32) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn norm(a: V3) -> V3 {
    let l = dot(a, a).sqrt();
    if l < 1e-9 {
        [0.0, 1.0, 0.0]
    } else {
        scale(a, 1.0 / l)
    }
}

/// Bends up to this sharp are drawn smooth (shared normals, mitred
/// members); a sharper one stays an edge (cosine of 30°).
const CREASE_COS: f32 = 0.866;
/// Members meet on the bisector of a bend up to this sharp (cosine of
/// 100°).
const MITRE_COS: f32 = -0.17;

/// A vertex to come: position, normal, texture coordinates.
type Vertex = (V3, V3, [f32; 2]);

/// How the coordinate v of a [`Member`] runs.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Courses {
    /// Around the member (rails, posts, beams, cables).
    Around,
    /// An upright wall: up from its foot, following its slope.
    Follow,
    /// An upright wall: the package height, level on a slope too.
    Level,
}

/// A member of rectangular section swept along a line ([`BridgeMesh::sweep`]).
#[derive(Debug, Clone, Copy)]
struct Member {
    /// Across and up (m).
    w: f32,
    h: f32,
    courses: Courses,
    piece: BridgePiece,
    /// u at the line's start.
    u0: f32,
    /// An upright wall's outer side is its right one (its top's v starts
    /// there).
    outer_right: bool,
    /// Whether the start's and the end's face are drawn (`false`: hidden
    /// in another member).
    caps: [bool; 2],
}

impl Member {
    fn new(piece: BridgePiece, w: f32, h: f32, u0: f32) -> Self {
        Self {
            w,
            h,
            courses: Courses::Around,
            piece,
            u0,
            outer_right: true,
            caps: [true, true],
        }
    }
}

/// One straight stretch of a [`Member`].
struct Stretch {
    from: V3,
    axis: V3,
    side: V3,
    up: V3,
    /// The horizontal direction (the axis itself where it is upright).
    flat: V3,
    len: f32,
}

impl BridgeMesh {
    fn vertex(&mut self, (p, n, uv): Vertex, piece: BridgePiece) -> u32 {
        self.positions.push(p);
        self.normals.push(n);
        self.uvs.push(uv);
        self.parts.push(piece.part());
        self.pieces.push(piece);
        self.edges.push(NO_EDGE);
        (self.positions.len() - 1) as u32
    }

    /// The two triangles of the quad a, b, c, d (vertices around its edge),
    /// each wound to face the quad's normals: on the inside of a kink the
    /// deck's edge stands still or goes back a millimetre between two
    /// sections, and the one triangle there says nothing about the other.
    fn face(&mut self, [a, b, c, d]: [u32; 4]) {
        let p = |i: u32| self.positions[i as usize];
        let n = [a, b, c, d]
            .iter()
            .fold([0.0; 3], |s, &i| add(s, self.normals[i as usize]));
        for [a, b, c] in [[a, b, c], [a, c, d]] {
            if dot(cross(sub(p(b), p(a)), sub(p(c), p(a))), n) >= 0.0 {
                self.indices.extend([a, b, c]);
            } else {
                self.indices.extend([a, c, b]);
            }
        }
    }

    /// A flat quad (a, b, c, d around its edge) facing `normal`.
    fn quad(&mut self, q: [V3; 4], normal: V3, uv: [[f32; 2]; 4], piece: BridgePiece) {
        let v = [0, 1, 2, 3].map(|k| self.vertex((q[k], normal, uv[k]), piece));
        self.face(v);
    }

    /// The next quad of a band: from the row `a` (or the vertices `last` of
    /// the quad before it) to the row `b`; returns `b`'s vertices.
    fn band(
        &mut self,
        last: Option<[u32; 2]>,
        a: [Vertex; 2],
        b: [Vertex; 2],
        piece: BridgePiece,
    ) -> [u32; 2] {
        let a = last.unwrap_or_else(|| a.map(|v| self.vertex(v, piece)));
        let b = b.map(|v| self.vertex(v, piece));
        self.face([a[0], a[1], b[1], b[0]]);
        b
    }

    /// A straight member from `a` to `b` (both on its centre line).
    fn beam(&mut self, a: V3, b: V3, member: Member) {
        self.sweep(&[a, b], member);
    }

    /// A member along the centre line `line`: one closed body, its section
    /// cut on the bisector at every bend, so no end faces hide inside it.
    /// A bend sharper than [`CREASE_COS`] stays an edge; at one sharper
    /// than [`MITRE_COS`], or where a stretch is too short for the cut, two
    /// bodies with end faces meet instead.
    fn sweep(&mut self, line: &[V3], m: Member) {
        let mut stretches: Vec<Stretch> = Vec::with_capacity(line.len());
        let Some(&first) = line.first() else {
            return;
        };
        let mut from = first;
        for &to in &line[1..] {
            let d = sub(to, from);
            let len = dot(d, d).sqrt();
            if len < 1e-4 {
                continue;
            }
            let axis = scale(d, 1.0 / len);
            let up0 = if axis[1].abs() > 0.95 {
                [1.0, 0.0, 0.0]
            } else {
                [0.0, 1.0, 0.0]
            };
            let side = norm(cross(axis, up0));
            stretches.push(Stretch {
                from,
                axis,
                side,
                up: norm(cross(side, axis)),
                flat: if axis[0].hypot(axis[2]) > 1e-3 {
                    norm([axis[0], 0.0, axis[2]])
                } else {
                    axis
                },
                len,
            });
            from = to;
        }
        let end = from;
        let n = stretches.len();
        if n == 0 {
            return;
        }
        let upright = m.courses != Courses::Around;
        // The section's corners: bottom left, bottom right, top right, top
        // left; square to a stretch's axis …
        let square = |p: V3, s: &Stretch| {
            [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0f32)].map(|(i, j)| {
                add(
                    add(p, scale(s.side, i * m.w / 2.0)),
                    scale(s.up, j * m.h / 2.0),
                )
            })
        };
        // … or cut where stretches `k - 1` and `k` meet: on their bisector,
        // for an upright wall on the vertical plane through it (so its
        // courses are not squeezed where the slope changes).
        let mitre = |k: usize| {
            let (s, t) = (&stretches[k - 1], &stretches[k]);
            let plane = if upright {
                norm(add(s.flat, t.flat))
            } else {
                norm(add(s.axis, t.axis))
            };
            let cut = |q: V3, s: &Stretch| {
                let off = dot(sub(q, t.from), plane) / dot(s.axis, plane);
                sub(q, scale(s.axis, off))
            };
            let (a, b) = (square(t.from, s), square(t.from, t));
            [0, 1, 2, 3].map(|c| scale(add(cut(a[c], s), cut(b[c], t)), 0.5))
        };
        // Joint k: between stretches k - 1 and k.
        let mut joined: Vec<bool> = (0..=n)
            .map(|k| {
                k > 0 && k < n && {
                    let (s, t) = (&stretches[k - 1], &stretches[k]);
                    dot(s.axis, t.axis) >= MITRE_COS
                        && dot(s.side, t.side) >= MITRE_COS
                        && dot(s.flat, t.flat) >= MITRE_COS
                }
            })
            .collect();
        // The section at both ends of every stretch.
        let rings = loop {
            let rings: Vec<[[V3; 4]; 2]> = stretches
                .iter()
                .enumerate()
                .map(|(k, s)| {
                    let to = stretches.get(k + 1).map_or(end, |t| t.from);
                    [(k, s.from), (k + 1, to)]
                        .map(|(j, p)| if joined[j] { mitre(j) } else { square(p, s) })
                })
                .collect();
            // Stretches too short for the cuts at their ends.
            let folded: Vec<usize> = (0..n)
                .filter(|&k| {
                    let (s, [a, b]) = (&stretches[k], &rings[k]);
                    (joined[k] || joined[k + 1])
                        && (0..4).any(|c| dot(sub(b[c], a[c]), s.axis) < 0.2 * s.len)
                })
                .collect();
            if folded.is_empty() {
                break rings;
            }
            for k in folded {
                (joined[k], joined[k + 1]) = (false, false);
            }
        };
        // Joints drawn round: the faces share their vertices there.
        let smooth: Vec<bool> = (0..=n)
            .map(|k| {
                joined[k] && {
                    let (s, t) = (&stretches[k - 1], &stretches[k]);
                    dot(s.axis, t.axis) >= CREASE_COS
                        && dot(s.side, t.side) >= CREASE_COS
                        && dot(s.flat, t.flat) >= CREASE_COS
                }
            })
            .collect();
        // The four long faces: two corners, the outward normal, v at both
        // corners (upright walls' sides: below).
        let (w, h) = (m.w, m.h);
        let top = |corner_right: bool| {
            if corner_right == m.outer_right {
                0.0
            } else {
                w
            }
        };
        // (corners, normal: side or up and its sign, v)
        let faces: [([usize; 2], bool, f32, [f32; 2]); 4] = match m.courses {
            Courses::Around => [
                ([0, 3], true, -1.0, [0.0, h]),
                ([3, 2], false, 1.0, [h, h + w]),
                ([2, 1], true, 1.0, [h + w, 2.0 * h + w]),
                ([1, 0], false, -1.0, [2.0 * h + w, 2.0 * (h + w)]),
            ],
            Courses::Follow | Courses::Level => {
                let base = if m.courses == Courses::Follow { h } else { 0.0 };
                [
                    ([0, 3], true, -1.0, [0.0, h]),
                    ([3, 2], false, 1.0, [base + top(false), base + top(true)]),
                    ([1, 2], true, 1.0, [0.0, h]),
                    ([0, 1], false, -1.0, [-top(false), -top(true)]),
                ]
            }
        };
        for (corners, is_side, sign, v) in faces {
            let wall = upright && is_side;
            let normal = |s: &Stretch| scale(if is_side { s.side } else { s.up }, sign);
            let mut last: Option<([u32; 2], f32)> = None;
            // u at the current stretch's start point.
            let mut start = m.u0;
            for k in 0..n {
                let s = &stretches[k];
                let cos = dot(s.axis, s.flat);
                let row = rings[k].map(|r| corners.map(|c| r[c]));
                // Metres along the stretch from its start point: on a wall
                // per corner, measured level or along the slope; else along
                // the axis, the mean of the face's two edges.
                let along = |p: [V3; 2]| {
                    if wall {
                        let per = if m.courses == Courses::Level {
                            1.0
                        } else {
                            cos
                        };
                        p.map(|q| dot(sub(q, s.from), s.flat) / per)
                    } else {
                        let t = p.map(|q| dot(sub(q, s.from), s.axis));
                        [(t[0] + t[1]) / 2.0; 2]
                    }
                };
                if !joined[k] {
                    last = None;
                }
                let first = along(row[0]);
                if let Some((_, u)) = last {
                    start = u - (first[0] + first[1]) / 2.0;
                }
                if !smooth[k] {
                    last = None;
                }
                let v_at = |p: [V3; 2], cut: bool| {
                    if !wall {
                        v
                    } else if m.courses == Courses::Level {
                        [p[0][1], p[1][1]]
                    } else if cut {
                        [0.0, p[1][1] - p[0][1]]
                    } else {
                        [0.0, h / cos]
                    }
                };
                let normal_at = |j: usize| {
                    if smooth[j] {
                        norm(add(normal(&stretches[j - 1]), normal(&stretches[j])))
                    } else {
                        normal(s)
                    }
                };
                let vertices = |e: usize| {
                    let (t, v) = (along(row[e]), v_at(row[e], joined[k + e]));
                    let nrm = normal_at(k + e);
                    [0, 1].map(|c| (row[e][c], nrm, [start + t[c], v[c]]))
                };
                let (a, b) = (vertices(0), vertices(1));
                let ids = self.band(last.map(|l| l.0), a, b, m.piece);
                last = Some((ids, (b[0].2[0] + b[1].2[0]) / 2.0));
                start += if wall && m.courses == Courses::Level {
                    s.len * cos
                } else {
                    s.len
                };
            }
        }
        // The end faces.
        let mut u = m.u0;
        for (k, s) in stretches.iter().enumerate() {
            for (e, &ring) in rings[k].iter().enumerate() {
                if joined[k + e] || (k + e == 0 && !m.caps[0]) || (k + e == n && !m.caps[1]) {
                    continue;
                }
                let foot = |c: usize| {
                    if m.courses == Courses::Level {
                        ring[c][1]
                    } else {
                        0.0
                    }
                };
                let u = u + e as f32 * s.len;
                self.quad(
                    ring,
                    scale(s.axis, if e == 0 { -1.0 } else { 1.0 }),
                    [
                        [u, foot(0)],
                        [u + w, foot(1)],
                        [u + w, foot(1) + h],
                        [u, foot(0) + h],
                    ],
                    m.piece,
                );
            }
            u += s.len;
        }
    }

    /// An upright box: footprint corners (x, z) from `bottom` to `top`; u
    /// around it from `u0`, v the height.
    fn block(&mut self, c: [[f32; 2]; 4], [bottom, top]: [f32; 2], u0: f32, piece: BridgePiece) {
        let mid = [
            c.iter().map(|p| p[0]).sum::<f32>() / 4.0,
            c.iter().map(|p| p[1]).sum::<f32>() / 4.0,
        ];
        let length = |i: usize| {
            let (p, q) = (c[i], c[(i + 1) % 4]);
            (q[0] - p[0]).hypot(q[1] - p[1])
        };
        let mut u = u0;
        for i in 0..4 {
            let (p, q) = (c[i], c[(i + 1) % 4]);
            let e = [q[0] - p[0], 0.0, q[1] - p[1]];
            let mut n = norm([e[2], 0.0, -e[0]]);
            let out = [
                (p[0] + q[0]) / 2.0 - mid[0],
                0.0,
                (p[1] + q[1]) / 2.0 - mid[1],
            ];
            if dot(n, out) < 0.0 {
                n = scale(n, -1.0);
            }
            let next = u + length(i);
            self.quad(
                [
                    [p[0], bottom, p[1]],
                    [q[0], bottom, q[1]],
                    [q[0], top, q[1]],
                    [p[0], top, p[1]],
                ],
                n,
                [[u, bottom], [next, bottom], [next, top], [u, top]],
                piece,
            );
            u = next;
        }
        let (a, b) = (length(0), length(1));
        let flat = [[u0, 0.0], [u0 + a, 0.0], [u0 + a, b], [u0, b]];
        for (y, up) in [(top, 1.0), (bottom, -1.0)] {
            self.quad(c.map(|p| [p[0], y, p[1]]), [0.0, up, 0.0], flat, piece);
        }
    }
}

/// The horizontal directions of the deck before and behind point `i` (the
/// same at an end).
fn directions(points: &[[f32; 3]], i: usize) -> Option<(V3, V3)> {
    let flat = |a: V3, b: V3| {
        let d = [b[0] - a[0], 0.0, b[2] - a[2]];
        (dot(d, d) > 1e-8).then(|| norm(d))
    };
    let p = *points.get(i)?;
    let before = points[..i].iter().rev().find_map(|&a| flat(a, p));
    let behind = points[i + 1..].iter().find_map(|&b| flat(p, b));
    Some((before.or(behind)?, behind.or(before)?))
}

/// A corner's section is at most this much wider than the deck (a turn of
/// about 120°).
pub(crate) const MITRE_MAX: f32 = 2.0;

/// Cross-section frame at a deck point: centre, right (horizontal), on the
/// bisector of a bend and longer there, so that the deck and its railings
/// keep their distance from the road on both sides of it.
pub(crate) fn frame(points: &[[f32; 3]], i: usize) -> (V3, V3) {
    let Some((a, b)) = directions(points, i) else {
        return (points[i], [0.0, 0.0, 1.0]);
    };
    let sum = add(a, b);
    let d = if dot(sum, sum) > 1e-6 { norm(sum) } else { a };
    let long = (1.0 / dot(d, a).max(1e-3)).min(MITRE_MAX);
    (points[i], [-d[2] * long, 0.0, d[0] * long])
}

/// The point `off` metres right (negative: left) of deck point `i`, on the
/// line that runs `off` beside the deck: where the section at `i` would
/// reach past a corner near it (the inside of a bend), the corner's point.
fn side_at(points: &[[f32; 3]], i: usize, off: f32) -> V3 {
    let (c, r) = frame(points, i);
    let q = add(c, scale(r, off));
    let reach = off.abs() * MITRE_MAX;
    // (The corners before i, then behind it.)
    let rows: [&mut dyn Iterator<Item = usize>; 2] =
        [&mut (1..i).rev(), &mut (i + 1..points.len().max(1) - 1)];
    for (k, row) in rows.into_iter().enumerate() {
        for j in row {
            let p = points[j];
            if (p[0] - c[0]).hypot(p[2] - c[2]) > reach {
                break;
            }
            let Some((a, b)) = directions(points, j) else {
                continue;
            };
            if dot(a, b) > 0.985 {
                continue;
            }
            let along = norm(add(a, b));
            let past = dot([q[0] - p[0], 0.0, q[2] - p[2]], along);
            if (k == 0 && past < 0.0) || (k == 1 && past > 0.0) {
                let (m, r) = frame(points, j);
                let m = add(m, scale(r, off));
                return [m[0], q[1], m[2]];
            }
        }
    }
    q
}

/// The truss sides and a covered bridge's posts and walls stand this far
/// inside the deck's edge (their centre line; m).
pub const TRUSS_INSET_M: f32 = 0.15;
/// A covered bridge's walls (posts to the eaves; m).
pub const COVERED_WALL_M: f32 = 2.6;

/// A suspension bridge's towers stand at these fractions of its length,
/// 0.2 m outside the deck's edge, 0.6 m square.
pub const SUSPENSION_TOWERS_AT: [f32; 2] = [0.08, 0.92];

/// The height of a suspension bridge's towers above the deck (m).
pub fn suspension_tower_m(len: f32) -> f32 {
    (len / 6.0).clamp(6.0, 30.0)
}

/// The height of a truss of a deck `len` metres long (m).
pub fn truss_height(len: f32) -> f32 {
    (len / 8.0).clamp(2.5, 7.0)
}

/// The deck's bottom at `along` metres (m).
pub fn deck_bottom(b: &Bridge, along: f32) -> f32 {
    b.at(along).0[1] - DECK_TOP_BELOW_M - b.deck_m
}

/// One side of the deck: its top edge as drawn, the texture coordinate u
/// along it and its smooth normals.
struct DeckSide {
    /// The edge's points (one per deck point), at the deck's top.
    edge: Vec<V3>,
    /// Metres along the edge at each point: level on a bridge with level
    /// courses, else along its slope.
    u: Vec<f32>,
    /// Per stretch between two points: the normals at its start and end
    /// (the same at a joint unless it is sharper than [`CREASE_COS`]).
    normals: Vec<[V3; 2]>,
    /// Deck metres at each point ([`Bridge::length_m`]'s measure).
    along: Vec<f32>,
}

impl DeckSide {
    fn new(b: &Bridge, side: f32, along: &[f32], u0: f32) -> Self {
        let n = b.points.len();
        let k = usize::from(side > 0.0);
        let edge: Vec<V3> = (0..n)
            .map(|i| {
                let half = b.width_m / 2.0 + b.reach_at(k, along[i]);
                add(
                    side_at(&b.points, i, side * half),
                    [0.0, -DECK_TOP_BELOW_M, 0.0],
                )
            })
            .collect();
        let mut u = vec![u0; n];
        // Each stretch's own normal: square to the wall as drawn, outwards.
        let mut walls = Vec::with_capacity(n - 1);
        for i in 0..n - 1 {
            let d = sub(edge[i + 1], edge[i]);
            let flat = d[0].hypot(d[2]);
            u[i + 1] = u[i]
                + if b.level_courses() {
                    flat
                } else {
                    flat.hypot(d[1])
                };
            let out = norm(scale(frame(&b.points, i).1, side));
            walls.push(if flat < 1e-4 {
                out
            } else {
                let w = [-d[2] / flat, 0.0, d[0] / flat];
                if dot(w, out) < 0.0 { scale(w, -1.0) } else { w }
            });
        }
        let joint = |i: usize, own: V3| {
            if i == 0 || i == n - 1 || dot(walls[i - 1], walls[i]) < CREASE_COS {
                own
            } else {
                norm(add(walls[i - 1], walls[i]))
            }
        };
        let normals = walls
            .iter()
            .enumerate()
            .map(|(i, &w)| [joint(i, w), joint(i + 1, w)])
            .collect();
        Self {
            edge,
            u,
            normals,
            along: along.to_vec(),
        }
    }

    /// The stretch `along` metres along the deck and the place in it (0–1).
    fn at(&self, along: f32) -> (usize, f32) {
        let last = self.along.len() - 2;
        let i = (0..last)
            .find(|&i| self.along[i + 1] >= along)
            .unwrap_or(last);
        let len = self.along[i + 1] - self.along[i];
        let t = if len > 1e-6 {
            ((along - self.along[i]) / len).clamp(0.0, 1.0)
        } else {
            0.0
        };
        (i, t)
    }

    fn u_at(&self, along: f32) -> f32 {
        let (i, t) = self.at(along);
        self.u[i] + (self.u[i + 1] - self.u[i]) * t
    }

    fn normal_at(&self, along: f32) -> V3 {
        let (i, t) = self.at(along);
        let [a, b] = self.normals[i];
        norm(add(scale(a, 1.0 - t), scale(b, t)))
    }
}

/// Where a bridge's textures start (m along it): from its way and edge, so
/// that two bridges beside each other do not look alike and the same
/// bridge always looks the same.
fn texture_start(b: &Bridge) -> f32 {
    let h = (b.osm_way as u64 ^ b.edge.0.rotate_left(32)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    // 0 – 15.9 m in steps of 1/16 m.
    (h >> 56) as f32 / 16.0
}

/// `b` with a deck point at each of `along` (m).
fn with_points_at(b: &Bridge, along: impl Iterator<Item = f32>) -> Bridge {
    let mut at: Vec<(f32, V3)> = Vec::with_capacity(b.points.len());
    let mut walked = 0.0;
    for (i, &p) in b.points.iter().enumerate() {
        if i > 0 {
            let q = b.points[i - 1];
            walked += (p[0] - q[0]).hypot(p[2] - q[2]);
        }
        at.push((walked, p));
    }
    for s in along {
        if s > 0.0 && s < walked && at.iter().all(|a| (a.0 - s).abs() > DOUBLE_M) {
            at.push((s, b.at(s).0));
        }
    }
    at.sort_by(|a, b| a.0.total_cmp(&b.0));
    Bridge {
        points: at.into_iter().map(|a| a.1).collect(),
        ..b.clone()
    }
}

/// The geometry of a bridge (see [`BridgePiece`] for its pieces and their
/// texture coordinates). The coordinates follow [`Bridge::material`]
/// ([`Bridge::level_courses`]): a caller that draws the bridge in another
/// material sets it before.
pub fn bridge_mesh(b: &Bridge) -> BridgeMesh {
    // A section where the deck's edge comes nearer to the road.
    let cut;
    let b = if b.sides.reach.iter().all(Vec::is_empty) {
        b
    } else {
        cut = with_points_at(b, b.sides.reach.iter().flatten().map(|p| p[0]));
        &cut
    };
    let mut m = BridgeMesh::default();
    let n = b.points.len();
    if n < 2 {
        return m;
    }
    let half = b.width_m / 2.0 + KERB_M;
    let up = [0.0, 1.0, 0.0];
    let u0 = texture_start(b);
    let level = b.level_courses();
    // Metres along the centre line: level (the railings' and piers'
    // measure) and along its slope (the texture's).
    let mut along = vec![0.0f32; n];
    let mut centre_u = vec![u0; n];
    for i in 1..n {
        let d = sub(b.points[i], b.points[i - 1]);
        let flat = d[0].hypot(d[2]);
        along[i] = along[i - 1] + flat;
        centre_u[i] = centre_u[i - 1] + flat.hypot(d[1]);
    }
    let sides = [
        DeckSide::new(b, -1.0, &along, u0),
        DeckSide::new(b, 1.0, &along, u0),
    ];
    // Deck: top (kerbs and under the road), underside, sides, end caps.
    let bottom = |p: V3| add(p, [0.0, -b.deck_m, 0.0]);
    let (mut tops, mut unders) = (None, None);
    for i in 0..n - 1 {
        let row = |j: usize, dy: f32, normal: V3| {
            [(0usize, -1.0f32), (1, 1.0)].map(|(k, sign)| {
                let p = add(sides[k].edge[j], [0.0, dy, 0.0]);
                let v = sign * (b.width_m / 2.0 + b.reach_at(k, along[j]));
                (p, normal, [centre_u[j], v])
            })
        };
        let (a, c) = (row(i, 0.0, up), row(i + 1, 0.0, up));
        tops = Some(m.band(tops, a, c, BridgePiece::DeckTop));
        let down = [0.0, -1.0, 0.0];
        let (a, c) = (row(i, -b.deck_m, down), row(i + 1, -b.deck_m, down));
        unders = Some(m.band(unders, a, c, BridgePiece::Underside));
    }
    // v of a point of a side's top and bottom edge.
    let side_v = |top: V3| {
        if level {
            [top[1], top[1] - b.deck_m]
        } else {
            [b.deck_m, 0.0]
        }
    };
    for s in &sides {
        let mut last = None;
        for i in 0..n - 1 {
            let row = |j: usize, normal: V3| {
                let (top, v) = (s.edge[j], side_v(s.edge[j]));
                [
                    (top, normal, [s.u[j], v[0]]),
                    (bottom(top), normal, [s.u[j], v[1]]),
                ]
            };
            let [a, c] = s.normals[i];
            let ids = m.band(last, row(i, a), row(i + 1, c), BridgePiece::DeckSide);
            let smooth = s.normals.get(i + 1).is_some_and(|next| next[0] == c);
            last = smooth.then_some(ids);
        }
    }
    for i in 0..m.edges.len() {
        if m.pieces[i] == BridgePiece::DeckSide {
            // The band's rows: the top edge, the bottom one.
            m.edges[i] = if i % 2 == 0 { b.deck_m } else { 0.0 };
        }
    }
    for (i, s) in [(0usize, -1.0f32), (n - 1, 1.0)] {
        let (c0, c1) = (
            b.points[i.saturating_sub(1).min(n - 2)],
            b.points[(i + 1).min(n - 1).max(1)],
        );
        let dir = norm([c1[0] - c0[0], 0.0, c1[2] - c0[2]]);
        let (l, r) = (sides[0].edge[i], sides[1].edge[i]);
        let (u, [t, f]) = (sides[0].u[i], side_v(l));
        let wide = b.width_m + b.reach_at(0, along[i]) + b.reach_at(1, along[i]);
        let round = u + s * wide;
        m.quad(
            [l, r, bottom(r), bottom(l)],
            scale(dir, s),
            [[u, t], [round, t], [round, f], [u, f]],
            BridgePiece::DeckEnd,
        );
        let at = m.edges.len() - 4;
        m.edges[at..].copy_from_slice(&[b.deck_m, b.deck_m, 0.0, 0.0]);
    }
    // Parapets or railings on both edges, along their runs (cut back at
    // junctions by the builder, [`Bridge::rails`]).
    let lift = |p: V3, dy: f32| add(p, [0.0, dy - DECK_TOP_BELOW_M, 0.0]);
    for (side, deck_side) in sides.iter().enumerate() {
        for barrier in b.barriers(side) {
            let line = b.barrier_line(&barrier);
            let (from, to) = (barrier.from_m(), barrier.to_m());
            match barrier.railing {
                Railing::Parapet => {
                    let line: Vec<V3> = line.iter().map(|&p| lift(p, PARAPET_H_M / 2.0)).collect();
                    let first = m.edges.len();
                    m.sweep(
                        &line,
                        Member {
                            courses: if level {
                                Courses::Level
                            } else {
                                Courses::Follow
                            },
                            outer_right: side == 1,
                            ..Member::new(
                                BridgePiece::Parapet,
                                PARAPET_T_M,
                                PARAPET_H_M,
                                deck_side.u_at(from),
                            )
                        },
                    );
                    for i in first..m.edges.len() {
                        let p = m.positions[i];
                        let y = b.deck_near(p[0], p[2]).map_or(p[1], |(_, y)| y);
                        let top = p[1] - y > PARAPET_H_M / 2.0;
                        m.edges[i] = if top { 0.0 } else { PARAPET_H_M };
                    }
                }
                Railing::Rail => {
                    for h in [RAIL_H_M, RAIL_H_M * 0.5] {
                        let line: Vec<V3> = line.iter().map(|&p| lift(p, h)).collect();
                        let u = deck_side.u_at(from);
                        m.sweep(&line, Member::new(BridgePiece::Rail, 0.07, 0.07, u));
                    }
                    let posts = b.post_places(from, to);
                    for (k, &s) in posts.iter().enumerate() {
                        let foot = lift(b.side_point(s, barrier.off_at(s)), 0.0);
                        m.beam(
                            foot,
                            add(foot, [0.0, RAIL_H_M, 0.0]),
                            Member {
                                // Its foot stands on the deck (a run's end
                                // posts may stand half over the deck's end).
                                caps: [k == 0 || k == posts.len() - 1, true],
                                ..Member::new(BridgePiece::Post, 0.08, 0.08, u0 + s)
                            },
                        );
                    }
                }
            }
        }
    }
    // Abutments: blocks at both ends, from the deck bottom into the ground.
    let len = along[n - 1];
    for (k, s) in [(0usize, 0.0f32), (1, len)] {
        let (c, d) = b.at(s);
        let r = [-d[1], d[0]];
        let into = if k == 0 { -1.0 } else { 1.0 };
        let (l0, l1) = (s - into * 1.2, s + into * 1.0);
        let p = |along_off: f32, side: f32| {
            let t = along_off - s;
            [
                c[0] + d[0] * t + r[0] * side * (half + 0.3),
                c[2] + d[1] * t + r[1] * side * (half + 0.3),
            ]
        };
        let top = c[1] - DECK_TOP_BELOW_M - b.deck_m;
        let foot = b.abutment_foot_y[k] - FOUNDATION_M;
        if top - foot > 0.1 {
            m.block(
                [p(l0, -1.0), p(l1, -1.0), p(l1, 1.0), p(l0, 1.0)],
                [foot, top],
                u0 + s,
                BridgePiece::Abutment,
            );
        }
    }
    // Piers.
    for pier in &b.piers {
        let (c, d) = b.at(pier.along_m);
        let r = [-d[1], d[0]];
        let (hl, hw) = (0.7f32, (half * 0.75).max(1.0));
        let p = |a: f32, w: f32| [c[0] + d[0] * a + r[0] * w, c[2] + d[1] * a + r[1] * w];
        let top = deck_bottom(b, pier.along_m);
        let foot = pier.foot_y - FOUNDATION_M;
        if top - foot > 0.1 {
            m.block(
                [p(-hl, -hw), p(hl, -hw), p(hl, hw), p(-hl, hw)],
                [foot, top],
                u0 + pier.along_m,
                BridgePiece::Pier,
            );
        }
    }
    arches(&mut m, b, &sides);
    // Structure above the deck.
    match b.structure {
        BridgeStructure::Truss => truss(&mut m, b, u0),
        BridgeStructure::Suspension => suspension(&mut m, b, u0),
        BridgeStructure::Covered => covered(&mut m, b, u0),
        BridgeStructure::Beam | BridgeStructure::Arch => {}
    }
    m
}

/// Arches: spandrel walls on both faces and the arch underside.
fn arches(m: &mut BridgeMesh, b: &Bridge, sides: &[DeckSide; 2]) {
    let half = b.width_m / 2.0 + KERB_M;
    // Per side: u where the arch before ended.
    let mut ended: [Option<(f32, f32)>; 2] = [None, None];
    for a in &b.arches {
        let span = (a.to_m - a.from_m).max(0.1);
        let steps = ((span / 1.0).ceil() as usize).clamp(8, 48);
        let at = |j: usize| {
            let f = j as f32 / steps as f32;
            let s = a.from_m + span * f;
            let (c, d) = b.at(s);
            (s, c, [-d[1], 0.0, d[0]], a.underside_y(f))
        };
        let point = |c: V3, r: V3, side: f32, y: f32| {
            let h = add(c, scale(r, side * half));
            [h[0], y, h[2]]
        };
        for (k, side) in [(0usize, -1.0f32), (1, 1.0)] {
            // On from the arch before, else as the deck's side above.
            let mut u = match ended[k] {
                Some((s, u)) if (s - a.from_m).abs() < 0.01 => u,
                _ => sides[k].u_at(a.from_m),
            };
            let mut last = None;
            for j in 0..steps {
                let ((s0, c0, r0, y0), (s1, c1, r1, y1)) = (at(j), at(j + 1));
                let (t0, t1) = (deck_bottom(b, s0), deck_bottom(b, s1));
                let (p, q) = (point(c0, r0, side, y0), point(c1, r1, side, y1));
                let u1 = u + (q[0] - p[0]).hypot(q[2] - p[2]);
                if t0 > y0 + 0.01 || t1 > y1 + 0.01 {
                    let row = |p: V3, s: f32, t: f32, u: f32| {
                        let nrm = sides[k].normal_at(s);
                        [(p, nrm, [u, p[1]]), ([p[0], t, p[2]], nrm, [u, t])]
                    };
                    let rows = (row(p, s0, t0, u), row(q, s1, t1, u1));
                    let old = last;
                    let ids = m.band(last, rows.0, rows.1, BridgePiece::ArchWall);
                    // The deck's bottom edge, square to this step's line.
                    let square = u1 - u;
                    let square = square / square.hypot(q[1] - p[1]).max(1e-6);
                    for (id, high) in [(ids[1] - 2, t0 - p[1]), (ids[1], t1 - q[1])] {
                        let high = high.max(0.0) * square;
                        // Shared with the step before: between both.
                        m.edges[id as usize] = match (old, id == ids[1]) {
                            (Some(_), false) => (m.edges[id as usize] + high) / 2.0,
                            _ => high,
                        };
                        m.edges[id as usize - 1] = 0.0;
                    }
                    last = Some(ids);
                } else {
                    last = None;
                }
                u = u1;
            }
            ended[k] = Some((a.to_m, u));
        }
        // Underside of the arch, facing down and in.
        let mut v = 0.0;
        for j in 0..steps {
            let ((_, c0, r0, y0), (_, c1, r1, y1)) = (at(j), at(j + 1));
            let d = [c1[0] - c0[0], y1 - y0, c1[2] - c0[2]];
            let v1 = v + dot(d, d).sqrt();
            let mut nrm = norm(cross(r0, norm(d)));
            if nrm[1] > 0.0 {
                nrm = scale(nrm, -1.0);
            }
            m.quad(
                [
                    point(c0, r0, -1.0, y0),
                    point(c0, r0, 1.0, y0),
                    point(c1, r1, 1.0, y1),
                    point(c1, r1, -1.0, y1),
                ],
                nrm,
                [[-half, v], [half, v], [half, v1], [-half, v1]],
                BridgePiece::ArchUnderside,
            );
            v = v1;
        }
    }
}

/// The truss sides stand on the railings' line and follow their runs: cut
/// back at junctions with them (decision 2026-12-20: no wall on a road
/// surface, [`crate::bridge_clip`]).
fn truss(m: &mut BridgeMesh, b: &Bridge, u0: f32) {
    let half = b.width_m / 2.0 + KERB_M;
    let h = truss_height(b.length_m());
    let member = |w: f32, u: f32| Member::new(BridgePiece::Truss, w, w, u);
    for (si, side) in [(0usize, -1.0f32), (1, 1.0)] {
        for [from, to] in b.rail_runs(si) {
            let run = to - from;
            if run < 1e-3 {
                continue;
            }
            let bays = (run / h).round().max(1.0) as usize;
            let u = |k: usize| u0 + from + run * k as f32 / bays as f32;
            let nodes: Vec<V3> = (0..=bays)
                .map(|k| {
                    b.side_point(
                        from + run * k as f32 / bays as f32,
                        side * (half - TRUSS_INSET_M),
                    )
                })
                .collect();
            let node = |k: usize, top: bool| add(nodes[k], [0.0, if top { h } else { 0.0 }, 0.0]);
            for top in [true, false] {
                let chord: Vec<V3> = (0..=bays).map(|k| node(k, top)).collect();
                m.sweep(&chord, member(0.3, u(0)));
            }
            // The posts and diagonals end inside the chords; only the end
            // posts reach half their width past the chords' ends.
            for k in 0..=bays {
                m.beam(
                    node(k, false),
                    node(k, true),
                    Member {
                        caps: [k == 0 || k == bays; 2],
                        ..member(0.25, u(k))
                    },
                );
            }
            for k in 0..bays {
                let (a, c) = if k % 2 == 0 {
                    (node(k, false), node(k + 1, true))
                } else {
                    (node(k, true), node(k + 1, false))
                };
                m.beam(
                    a,
                    c,
                    Member {
                        caps: [false; 2],
                        ..member(0.2, u(k))
                    },
                );
            }
        }
    }
}

/// A suspension bridge's towers, main cables and hangers.
fn suspension(m: &mut BridgeMesh, b: &Bridge, u0: f32) {
    let half = b.width_m / 2.0 + KERB_M;
    let len = b.length_m();
    let tower = suspension_tower_m(len);
    let ends = SUSPENSION_TOWERS_AT.map(|f| len * f);
    for side in [-1.0f32, 1.0] {
        let beside = |s: f32, dy: f32| {
            let (c, d) = b.at(s);
            let r = [-d[1], 0.0, d[0]];
            add(add(c, scale(r, side * (half + 0.2))), [0.0, dy, 0.0])
        };
        for &s in &ends {
            m.beam(
                beside(s, -b.deck_m),
                beside(s, tower),
                Member::new(BridgePiece::Tower, 0.6, 0.6, u0 + s),
            );
        }
        // The main cable sags to just above the deck in the middle.
        let segs = 16;
        let s_at = |j: usize| ends[0] + (ends[1] - ends[0]) * (j as f32 / segs as f32);
        let cable = |j: usize| {
            let u = j as f32 / segs as f32;
            let sag = tower * (1.0 - 4.0 * u * (1.0 - u)) + 1.0;
            beside(s_at(j), sag.min(tower))
        };
        let line: Vec<V3> = (0..=segs).map(cable).collect();
        m.sweep(&line, Member::new(BridgePiece::Cable, 0.12, 0.12, u0));
        for (j, &p) in line.iter().enumerate().take(segs) {
            let deck = b.at(s_at(j)).0[1];
            if p[1] - deck > 0.5 {
                m.beam(
                    [p[0], deck, p[2]],
                    p,
                    Member {
                        // Its top ends inside the main cable.
                        caps: [true, false],
                        ..Member::new(BridgePiece::Cable, 0.04, 0.04, u0 + s_at(j))
                    },
                );
            }
        }
    }
}

/// A covered bridge's posts, board walls and gable roof.
fn covered(m: &mut BridgeMesh, b: &Bridge, u0: f32) {
    let half = b.width_m / 2.0 + KERB_M;
    let (wall, roof) = (COVERED_WALL_M, 1.4f32);
    // Posts and board walls along the railings' runs (cut back at
    // junctions with them, [`crate::bridge_clip`]).
    for (si, side) in [(0usize, -1.0f32), (1, 1.0)] {
        let runs: Vec<[f32; 2]> = b
            .rail_runs(si)
            .into_iter()
            .filter(|r| r[1] - r[0] >= 1e-3)
            .collect();
        for &[from, to] in &runs {
            let run = to - from;
            let posts = (run / 3.0).ceil().max(1.0) as usize;
            for k in 0..=posts {
                let s = from + run * k as f32 / posts as f32;
                let foot = b.side_point(s, side * (half - TRUSS_INSET_M));
                m.beam(
                    foot,
                    add(foot, [0.0, wall, 0.0]),
                    Member {
                        caps: [k == 0 || k == posts, true],
                        ..Member::new(BridgePiece::CoveredPost, 0.2, 0.2, u0 + s)
                    },
                );
            }
        }
        // Board walls from the deck to 1.2 m (open above).
        for (line, run) in b.rail_lines(si, TRUSS_INSET_M).iter().zip(&runs) {
            let line: Vec<V3> = line.iter().map(|&p| add(p, [0.0, 0.6, 0.0])).collect();
            m.sweep(
                &line,
                Member {
                    courses: Courses::Follow,
                    outer_right: si == 1,
                    ..Member::new(BridgePiece::Boards, 0.08, 1.2, u0 + run[0])
                },
            );
        }
    }
    // Gable roof: u along the eave, v up the slope.
    let n = b.points.len();
    let reach = half + 0.5;
    let slope = reach.hypot(roof);
    for side in [-1.0f32, 1.0] {
        let rows: Vec<[V3; 2]> = (0..n)
            .map(|i| {
                let c = b.points[i];
                [
                    add(side_at(&b.points, i, side * reach), [0.0, wall, 0.0]),
                    add(c, [0.0, wall + roof, 0.0]),
                ]
            })
            .collect();
        let normal = |i: usize| {
            let (_, r) = frame(&b.points, i);
            norm(add(scale(norm(r), side * roof), [0.0, reach, 0.0]))
        };
        // Its underside too, so the roof is solid from below.
        for face in [1.0f32, -1.0] {
            let mut u = u0;
            let mut last = None;
            for i in 0..n - 1 {
                let d = sub(rows[i + 1][0], rows[i][0]);
                let u1 = u + dot(d, d).sqrt();
                let row = |j: usize, u: f32| {
                    let nrm = scale(normal(j), face);
                    [(rows[j][0], nrm, [u, 0.0]), (rows[j][1], nrm, [u, slope])]
                };
                last = Some(m.band(last, row(i, u), row(i + 1, u1), BridgePiece::Roof));
                u = u1;
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn bridge(structure: BridgeStructure, railing: Railing) -> Bridge {
        Bridge {
            edge: EdgeId(7),
            osm_way: 42,
            structure,
            material: BridgeMaterial::Stone,
            source: BridgeSource::Tagged,
            railing,
            width_m: 5.0,
            deck_m: 0.6,
            // 40 m along +x, rising 1 m, 8 m above ground at 100 m.
            points: (0..=8)
                .map(|i| [i as f32 * 5.0, 108.0 + i as f32 / 8.0, 0.0])
                .collect(),
            abutment_foot_y: [104.0, 104.5],
            piers: vec![Pier {
                along_m: 20.0,
                foot_y: 100.0,
            }],
            arches: vec![],
            rails: None,
            sides: Default::default(),
        }
    }

    #[test]
    fn section_round_trip_and_codes() {
        let mut t = Bridges::new();
        let mut a = bridge(BridgeStructure::Arch, Railing::Parapet);
        a.arches = vec![Arch {
            from_m: 0.0,
            to_m: 20.0,
            spring_y: 101.0,
            crown_y: 107.0,
        }];
        t.insert(
            TileKey { x: -1, z: 2 },
            vec![a, bridge(BridgeStructure::Covered, Railing::Rail)],
        );
        let mut b = Vec::new();
        write_bridges(&t, &mut b);
        assert_eq!(read_bridges(&b).unwrap(), t);
        assert!(read_bridges(&b[..b.len() - 1]).is_err());
        for s in BridgeStructure::ALL {
            assert_eq!(BridgeStructure::from_code(s.code()), Some(*s));
        }
        assert_eq!(BridgeMaterial::from_code(9), None);
    }

    fn bounds(m: &BridgeMesh, part: BridgePart) -> ([f32; 3], [f32; 3]) {
        let mut lo = [f32::INFINITY; 3];
        let mut hi = [f32::NEG_INFINITY; 3];
        for (p, q) in m.positions.iter().zip(&m.parts) {
            if *q == part {
                for k in 0..3 {
                    lo[k] = lo[k].min(p[k]);
                    hi[k] = hi[k].max(p[k]);
                }
            }
        }
        (lo, hi)
    }

    #[test]
    fn beam_bridge_has_deck_parapets_piers_and_abutments() {
        let b = bridge(BridgeStructure::Beam, Railing::Parapet);
        let m = bridge_mesh(&b);
        assert_eq!(m.positions.len(), m.normals.len());
        assert!(m.indices.iter().all(|&i| (i as usize) < m.positions.len()));
        assert_eq!(m.indices.len() % 3, 0);
        // The deck top lies just under the road surface, its bottom a deck
        // thickness lower, as wide as the road plus its kerbs.
        let (lo, hi) = bounds(&m, BridgePart::Deck);
        assert!((hi[1] - (109.0 - DECK_TOP_BELOW_M)).abs() < 1e-3, "{hi:?}");
        assert!(
            (lo[1] - (108.0 - DECK_TOP_BELOW_M - 0.6)).abs() < 1e-3,
            "{lo:?}"
        );
        assert!((hi[2] - (2.5 + KERB_M)).abs() < 1e-3 && (lo[2] + 2.5 + KERB_M).abs() < 1e-3);
        // Parapets stand on the deck edges.
        let (lo, hi) = bounds(&m, BridgePart::Railing);
        assert!(hi[1] > 108.8 + PARAPET_H_M && lo[1] < 108.2);
        assert!(hi[2] > 2.5 + KERB_M - 0.01);
        // The pier reaches from the deck into the ground, abutments too.
        let (lo, hi) = bounds(&m, BridgePart::Pier);
        assert!((lo[1] - (100.0 - FOUNDATION_M)).abs() < 1e-3);
        assert!((hi[1] - deck_bottom(&b, 20.0)).abs() < 1e-3);
        assert!((lo[0] - 19.3).abs() < 1e-3 && (hi[0] - 20.7).abs() < 1e-3);
        let (lo, _) = bounds(&m, BridgePart::Abutment);
        assert!((lo[1] - (104.0 - FOUNDATION_M)).abs() < 1e-3);
        // Flat-shaded quads: unit normals.
        for n in &m.normals {
            assert!((dot(*n, *n) - 1.0).abs() < 1e-3);
        }
    }

    #[test]
    fn faces_point_outwards() {
        // Every triangle's winding agrees with its stored normal.
        for s in BridgeStructure::ALL {
            for r in Railing::ALL {
                let mut b = bridge(*s, *r);
                if *s == BridgeStructure::Arch {
                    b.arches = vec![Arch {
                        from_m: 0.0,
                        to_m: 40.0,
                        spring_y: 102.0,
                        crown_y: 107.2,
                    }];
                }
                let m = bridge_mesh(&b);
                assert!(!m.indices.is_empty());
                for t in m.indices.chunks(3) {
                    let p = |i: u32| m.positions[i as usize];
                    let n = cross(sub(p(t[1]), p(t[0])), sub(p(t[2]), p(t[0])));
                    if dot(n, n) < 1e-10 {
                        continue;
                    }
                    assert!(dot(n, m.normals[t[0] as usize]) >= -1e-4, "{s:?} {r:?}");
                }
            }
        }
    }

    /// A bridge with a kink of 13 degrees where its deck's edge comes nearer
    /// to the road 0.1 m behind it (Andorra, way 759206634): the deck's top
    /// had a hole there, 0.3 m long and as wide as the bridge.
    #[test]
    fn a_deck_has_no_hole_at_a_kink() {
        let kink = [
            [-5.8372, 125.881, 32.9648],
            [-5.4897, 125.6887, 37.6655],
            [-5.5356, 125.677, 37.9485],
            [-6.336, 125.473, 42.8838],
            [-7.1365, 125.268, 47.8193],
        ];
        for at in (0..60).map(|k| 4.3 + k as f32 * 0.02) {
            let mut b = bridge(BridgeStructure::Beam, Railing::Parapet);
            b.points = kink.to_vec();
            b.width_m = 3.5;
            b.rails = Some([vec![], vec![]]);
            let near = vec![[0.0, 0.0], [at - 2.9, 0.0], [at, 0.55], [12.0, 0.28]];
            for reach in [[vec![], near.clone()], [near, vec![]]] {
                b.sides.reach = reach;
                let m = bridge_mesh(&b);
                let covered = |x: f32, z: f32| {
                    m.indices.as_chunks::<3>().0.iter().any(|t| {
                        let v = t.map(|i| m.positions[i as usize]);
                        let turn =
                            |a: V3, b: V3| (b[2] - a[2]) * (x - a[0]) - (b[0] - a[0]) * (z - a[2]);
                        let c = [0, 1, 2].map(|k| turn(v[k], v[(k + 1) % 3]));
                        m.pieces[t[0] as usize] == BridgePiece::DeckTop
                            && c.iter().all(|c| *c >= -1e-5)
                    })
                };
                for k in 0..60 {
                    let s = 4.0 + k as f32 * 0.025;
                    for off in [-1.7, -0.8, 0.0, 0.8, 1.7] {
                        let p = b.side_point(s, off);
                        assert!(covered(p[0], p[2]), "a hole at {s} {off}, reach at {at}");
                    }
                }
            }
        }
    }

    #[test]
    fn arches_span_between_springing_and_deck() {
        let mut b = bridge(BridgeStructure::Arch, Railing::Parapet);
        b.piers.clear();
        b.arches = vec![
            Arch {
                from_m: 0.0,
                to_m: 20.0,
                spring_y: 101.0,
                crown_y: 107.0,
            },
            Arch {
                from_m: 20.0,
                to_m: 40.0,
                spring_y: 101.0,
                crown_y: 107.0,
            },
        ];
        let m = bridge_mesh(&b);
        let (lo, hi) = bounds(&m, BridgePart::Arch);
        assert!((lo[1] - 101.0).abs() < 1e-3, "{lo:?}");
        assert!(hi[1] <= deck_bottom(&b, 40.0) + 1e-3);
        // The crown (middle of the first arch) is at its crown height.
        let crown = m
            .positions
            .iter()
            .zip(&m.parts)
            .filter(|(p, q)| **q == BridgePart::Arch && (p[0] - 10.0).abs() < 0.01)
            .map(|(p, _)| p[1])
            .fold(f32::INFINITY, f32::min);
        assert!((crown - 107.0).abs() < 1e-3, "{crown}");
    }

    #[test]
    fn deck_lookup_and_length() {
        let b = bridge(BridgeStructure::Beam, Railing::Rail);
        assert!((b.length_m() - 40.0).abs() < 1e-4);
        let (d, y) = b.deck_near(10.0, 1.5).unwrap();
        assert!((d - 1.5).abs() < 1e-5 && (y - 108.25).abs() < 1e-4);
        let (p, dir) = b.at(25.0);
        assert!((p[0] - 25.0).abs() < 1e-4 && (dir[0] - 1.0).abs() < 1e-5);
        assert_eq!(b.at(99.0).0, b.points[8]);
    }

    /// Section `BRSD` round trip, and a newer layout is refused by name (the
    /// reader skips it).
    #[test]
    fn the_sides_section_round_trips() {
        let mut t = Bridges::new();
        let mut a = bridge(BridgeStructure::Beam, Railing::Parapet);
        a.sides = BridgeSides {
            barriers: vec![StripBarrier {
                side: 1,
                railing: Railing::Rail,
                pts: vec![[0.0, 2.7], [12.0, 2.8], [40.0, 3.0]],
            }],
            reach: [vec![], vec![[0.0, 0.1], [40.0, 0.6]]],
        };
        let whole = bridge(BridgeStructure::Beam, Railing::Rail);
        t.insert(TileKey { x: 3, z: -1 }, vec![whole.clone(), a]);
        let mut b = Vec::new();
        assert!(write_bridge_sides(&t, &mut b));
        let mut read = t.clone();
        for r in read.values_mut().flatten() {
            r.sides = Default::default();
        }
        apply_bridge_sides(&mut read, read_bridge_sides(&b).unwrap());
        assert_eq!(read, t);
        assert!(read_bridge_sides(&b[..b.len() - 1]).is_err());
        b[0] = 9;
        assert!(read_bridge_sides(&b).unwrap_err().contains("not supported"));
        let plain = Bridges::from([(TileKey { x: 0, z: 0 }, vec![whole])]);
        assert!(!write_bridge_sides(&plain, &mut Vec::new()));
    }

    /// The footbridge near Steg (47.13684 N 9.57420 E, test build of
    /// 2026-12-29): its road turns by 47 degrees and the corner was stored
    /// twice, 3 mm apart. The sections stood square to both roads, so the
    /// inner railings crossed each other. Now they meet on the bisector: a
    /// railing keeps its distance from the road's middle on both sides of
    /// the corner, none reaches over the road, and a post stands there.
    #[test]
    fn railings_meet_at_a_corner() {
        let stored = vec![
            [46.7057f32, 89.426, 77.5984],
            [44.412, 88.859, 73.1555],
            [42.5197, 88.3912, 69.4902],
            [42.1188, 88.292, 68.7124],
            [39.8286, 87.725, 64.2676],
            [39.827, 87.7246, 64.2644],
            [41.201, 87.2706, 60.5117],
        ];
        let mut t = Bridges::new();
        let b = Bridge {
            width_m: 1.8,
            points: stored,
            piers: vec![],
            ..bridge(BridgeStructure::Beam, Railing::Rail)
        };
        t.insert(TileKey { x: 0, z: 0 }, vec![b]);
        let mut bytes = Vec::new();
        write_bridges(&t, &mut bytes);
        let b = read_bridges(&bytes)
            .unwrap()
            .remove(&TileKey { x: 0, z: 0 });
        let b = &b.unwrap()[0];
        assert_eq!(b.points.len(), 6, "the doubled corner is one point");
        // Finely cut (a deck settled under a road's surface) as well.
        let mut fine = b.clone();
        fine.points = with_points_at(b, (0..=37).map(|k| k as f32 * 0.5)).points;
        for b in [b, &fine] {
            let off = 0.9 + KERB_M - 0.1;
            for side in 0..2 {
                let line = b.barrier_line(&b.barriers(side)[0]);
                for w in line.windows(2) {
                    for t in [0.0, 0.25, 0.5, 0.75, 1.0] {
                        let p = add(w[0], scale(sub(w[1], w[0]), t));
                        let (d, _) = b.deck_near(p[0], p[2]).unwrap();
                        assert!(d > off - 0.01, "{d} from the road's middle, {off} wanted");
                        assert!(d < off * 1.2, "{d}");
                    }
                    // Never back on itself.
                    let v = sub(w[1], w[0]);
                    let (a, c) = (b.points[0], b.points[b.points.len() - 1]);
                    assert!(dot(v, sub(c, a)) > -1e-4, "{v:?}");
                }
            }
            let posts = b.post_places(0.0, b.length_m());
            assert!(posts.iter().any(|s| (s - 15.0).abs() < 0.02), "{posts:?}");
            assert!(posts.windows(2).all(|w| w[1] - w[0] < 2.01 && w[1] > w[0]));
        }
    }
}
