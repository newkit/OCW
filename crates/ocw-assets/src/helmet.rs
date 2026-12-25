//! The generated helmets of the rider (spec §2.6, v3.40; own work, MIT OR
//! Apache-2.0, built from plain points like [`crate::mesh`]).
//!
//! - The road-style helmets – the vented road helmet (the base kit), the
//!   lightweight and the aero road helmet – are a sculpted shell over the
//!   head ([`Dome`]): lanes from side to side, each running from the brow
//!   over the crown to the nape, a rear edge that juts out behind the
//!   head, vents cut into the lanes (recessed, with walls, in the dark
//!   detail colour), a dark lower band, the foam rim along the open edge,
//!   the retention band with its dial at the back and the straps.
//! - The time-trial helmet is a long teardrop lofted along the head
//!   ([`tt_grid`]): ear covers, the tail running down the back in the TT
//!   position, the integrated visor (the `lens` slot: mirrored) wrapping
//!   from temple to temple, two small intakes over the brow.
//!
//! - The red fedora (spec 4C *Free kit items*) is no helmet but a felt
//!   hat worn in the helmet slot ([`fedora_grid`]): a red crown with a
//!   centre crease and a pinch at the front, a black band with a small
//!   bow, a short brim turned up a little at the back and down a little at
//!   the front, a dark sweatband inside. No straps, no retention band.
//!
//! - The Christmas hat (spec 4C *Free kit items*) is a felt cone over a
//!   white fur band ([`christmas_grid`]), flopping over to the right with
//!   a white pompom at its tip; the "newk it" logo on the front of the
//!   band (`crate::livery::logo_layers`). No straps.
//!
//! The shell is the `helmet` slot (the rider's helmet colour, its finish
//! and the jersey designer's pattern, symmetric about x = 0 so the
//! pattern's centre stripe runs along the middle lane); vents, rim, band
//! and straps are `helmet_detail` (matte black). The far LOD gets the
//! shell alone, a few dozen triangles. Looks only: the helmets' physics
//! is the catalogue's (`assets/parts.toml`, `ocw_sim::build`).

use crate::stable::Stable;
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::f32::consts::{FRAC_PI_2, PI, TAU};

use glam::{Quat, Vec2, Vec3};

use crate::mesh::Parts;
use crate::pose::nodes::{HELMET_AERO, HELMET_ROAD};
use crate::rider::{Detail, opt};

/// The paint slots of a helmet.
pub const SHELL: &str = "helmet";
pub const DETAIL: &str = "helmet_detail";
pub const LENS: &str = "lens";
/// The red fedora's felt (a fixed colour: the hat is red whatever the
/// helmet colour).
pub const FELT: &str = "felt";
/// The Christmas hat's white fur band and pompom.
pub const FUR: &str = "fur";

/// The openings of the helmets and the pad towards the head: black, they
/// throw no light back.
pub const INSIDE: &str = "helmet_inside";

/// How deep the vents reach in under the shell (m).
pub const VENT_DEPTH: f32 = 0.015;
/// What the bottom of a vent leaves over the skin for the hair (m).
const HAIR_ROOM: f32 = 0.006;
/// The least a vent stays off the next one and off its cells' ends (m).
const RIB: f32 = 0.004;
/// The dark lip round a road helmet's edge (m high).
const LIP: f32 = 0.005;
/// The pad under the edge ends this far off the skin (m) and goes on this
/// far up along the head.
const PAD_GAP: f32 = 0.007;
const LINER: f32 = 0.014;
/// Triangle budgets of one helmet: up close and in the far LOD.
pub const MAX_TRIANGLES: usize = 900;
pub const MAX_TRIANGLES_FAR: usize = 64;

/// The helmets of the rider model (the kit slot `helmet`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Helmet {
    /// The vented road helmet (base kit).
    Road,
    /// The lightweight vented road helmet: more and larger vents.
    Light,
    /// The aero road helmet: a smooth, closed shell, a few ports.
    AeroRoad,
    /// The time-trial helmet: long tail and visor.
    TimeTrial,
    /// The red fedora: a felt hat in the helmet slot (spec 4C *Free kit
    /// items*).
    RedFedora,
    /// The Christmas hat with the "newk it" logo (spec 4C *Free kit
    /// items*).
    ChristmasHat,
}

impl Helmet {
    pub const ALL: [Helmet; 6] = [
        Helmet::Road,
        Helmet::Light,
        Helmet::AeroRoad,
        Helmet::TimeTrial,
        Helmet::RedFedora,
        Helmet::ChristmasHat,
    ];

    /// Whether it has straps under the chin and a retention band (the
    /// helmets; not the hats).
    pub fn has_straps(self) -> bool {
        !self.is_hat()
    }

    /// The hats worn in the helmet slot (spec 4C *Free kit items*).
    pub fn is_hat(self) -> bool {
        matches!(self, Helmet::RedFedora | Helmet::ChristmasHat)
    }

    /// Its triangle budget up close: the Christmas hat carries the logo
    /// as geometry on top of the helmets' budget.
    pub fn max_triangles(self) -> usize {
        if self == Helmet::ChristmasHat {
            MAX_TRIANGLES + christmas::LOGO_TRIANGLES
        } else {
            MAX_TRIANGLES
        }
    }

    /// The model node showing it.
    pub fn node(self) -> &'static str {
        match self {
            Helmet::Road => HELMET_ROAD,
            Helmet::Light => opt::HELMET_LIGHT,
            Helmet::AeroRoad => opt::HELMET_AERO_ROAD,
            Helmet::TimeTrial => HELMET_AERO,
            Helmet::RedFedora => opt::HELMET_RED_FEDORA,
            Helmet::ChristmasHat => opt::HELMET_CHRISTMAS_HAT,
        }
    }
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// What a cell of a hat's grid is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cell {
    /// Surface in a paint slot.
    Paint(&'static str),
}

/// A hat's surface: `pts[row][col]`; cell (r, c) spans rows r, r + 1 and
/// columns c, c + 1 (`wrap`: the last column joins the first, a closed
/// ring).
#[derive(Debug, Clone)]
pub struct Grid {
    pub pts: Vec<Vec<Vec3>>,
    pub wrap: bool,
}

type Ix = (usize, usize);

/// A slot's smooth surface while it is built: points, triangles, and the
/// grid point each point came from.
type SmoothShape = (Vec<Vec3>, Vec<[u32; 3]>, HashMap<Ix, u32>);

/// The kind of each cell of a grid: (row, column, centre) → kind.
pub type CellFn = Box<dyn Fn(usize, usize, Vec3) -> Cell>;

impl Grid {
    fn cols(&self) -> usize {
        self.pts[0].len()
    }

    /// Cells across and around.
    pub fn cells(&self) -> (usize, usize) {
        let around = if self.wrap {
            self.cols()
        } else {
            self.cols() - 1
        };
        (self.pts.len() - 1, around)
    }

    fn at(&self, (r, c): Ix) -> Vec3 {
        self.pts[r][c]
    }

    /// The corners of cell (r, c): (r, c), (r, c+1), (r+1, c), (r+1, c+1).
    fn corners(&self, r: usize, c: usize) -> [Ix; 4] {
        let c1 = (c + 1) % self.cols();
        [(r, c), (r, c1), (r + 1, c), (r + 1, c1)]
    }

    pub fn centre(&self, r: usize, c: usize) -> Vec3 {
        self.corners(r, c).iter().map(|&i| self.at(i)).sum::<Vec3>() / 4.0
    }

    /// The painted grid: cell kinds and the triangles wound outwards
    /// (seen from `inside`).
    fn layout(&self, inside: Vec3, cell: &impl Fn(usize, usize, Vec3) -> Cell) -> Layout {
        let (nr, nc) = self.cells();
        let kinds: Vec<Vec<Cell>> = (0..nr)
            .map(|r| (0..nc).map(|c| cell(r, c, self.centre(r, c))).collect())
            .collect();
        let tris = |r: usize, c: usize| {
            let [a, b, d, e] = self.corners(r, c);
            [[a, b, d], [b, e, d]]
        };
        let normal = |t: [Ix; 3]| {
            let [p, q, s] = t.map(|i| self.at(i));
            (q - p).cross(s - p)
        };
        // Every cell (r, c) with its kind, row by row.
        let all = || {
            kinds
                .iter()
                .enumerate()
                .flat_map(|(r, row)| row.iter().enumerate().map(move |(c, k)| (r, c, *k)))
        };
        let mut sum = 0.0;
        for (r, c, _) in all() {
            for t in tris(r, c) {
                let centroid = t.iter().map(|&i| self.at(i)).sum::<Vec3>() / 3.0;
                sum += normal(t).dot(centroid - inside);
            }
        }
        let flip = sum < 0.0;
        let mut oriented = Vec::new();
        for (r, c, _) in all() {
            let mut two = tris(r, c);
            if flip {
                for t in &mut two {
                    t.swap(1, 2);
                }
            }
            oriented.push(two);
        }
        Layout {
            kinds,
            oriented,
            cols: nc,
        }
    }

    /// The outer surface's triangles (every cell), outward wound: for tests (clipping).
    pub fn triangles(
        &self,
        inside: Vec3,
        cell: impl Fn(usize, usize, Vec3) -> Cell,
    ) -> Vec<[Vec3; 3]> {
        let l = self.layout(inside, &cell);
        let mut out = Vec::new();
        for two in &l.oriented {
            for t in two {
                let t = t.map(|i| self.at(i));
                if (t[1] - t[0]).cross(t[2] - t[0]).length_squared() > 1e-14 {
                    out.push(t);
                }
            }
        }
        out
    }

    /// Adds the surface to `p`, smooth per slot.
    pub fn emit(&self, p: &mut Parts, inside: Vec3, cell: impl Fn(usize, usize, Vec3) -> Cell) {
        let l = self.layout(inside, &cell);
        let mut smooth: BTreeMap<&'static str, SmoothShape> = BTreeMap::new();
        for (k, &two) in l.oriented.iter().enumerate() {
            let Cell::Paint(slot) = l.kinds[k / l.cols][k % l.cols];
            let (verts, tris, map) = smooth.entry(slot).or_default();
            for t in two {
                if !solid(&t.map(|i| self.at(i))) {
                    continue;
                }
                tris.push(t.map(|i| {
                    *map.entry(i).or_insert_with(|| {
                        verts.push(self.at(i));
                        verts.len() as u32 - 1
                    })
                }));
            }
        }
        for (slot, (verts, tris, _)) in smooth {
            p.slot(slot).add_smooth(&verts, &tris);
        }
    }
}

struct Layout {
    kinds: Vec<Vec<Cell>>,
    oriented: Vec<[[Ix; 3]; 2]>,
    cols: usize,
}

/// A road-style helmet's shell: a smooth egg over the head (`G(p) = 1`, a
/// superellipsoid about `centre` with its own radii to the front, the
/// back, up and down, narrower to the back), cut off along a level edge
/// (`rim`: its height all round the head). Its grid runs from the front
/// edge over the crown to the rear edge, the lanes side by side; all four
/// sides of the grid lie on the edge, so the shell is one closed cap with
/// an unbroken rim.
#[derive(Debug, Clone, Copy)]
pub struct Dome {
    pub centre: Vec3,
    pub width: f32,
    pub taper: f32,
    pub up: f32,
    pub down: f32,
    pub front: f32,
    pub back: f32,
    /// The edge's height over the skull's centre (m) by the angle round
    /// the head (degrees from the front, 180 the back).
    pub rim: [(f32, f32); 7],
}

/// The shells' roundness (2: an ellipsoid; more: fuller shoulders).
const ROUND: f32 = 2.25;

impl Dome {
    /// 1 on the shell, less inside; along a ray it grows with
    /// distance^[`ROUND`].
    fn level(&self, q: Vec3) -> f32 {
        let z = q.z / q.length().max(1e-6);
        let w = self.width * (1.0 - self.taper * smoothstep(-0.1, 1.0, z));
        let y = if q.y >= 0.0 { self.up } else { self.down };
        let l = if q.z >= 0.0 { self.back } else { self.front };
        (q.x.abs() / w).powf(ROUND) + (q.y.abs() / y).powf(ROUND) + (q.z.abs() / l).powf(ROUND)
    }

    /// The shell's point in direction `d` from its centre.
    fn point(&self, d: Vec3) -> Vec3 {
        let d = d.normalize();
        self.centre + d * self.level(d).powf(-1.0 / ROUND)
    }

    /// The outward normal at the shell's point `p`.
    fn normal(&self, p: Vec3) -> Vec3 {
        let (q, e) = (p - self.centre, 5e-4);
        let along = |v: Vec3| self.level(q + v * e) - self.level(q - v * e);
        Vec3::new(along(Vec3::X), along(Vec3::Y), along(Vec3::Z)).normalize_or(Vec3::Y)
    }

    /// The edge's height over the skull's centre `t` rad round the head.
    pub fn rim_height(&self, t: f32) -> f32 {
        let deg = t.abs().to_degrees();
        let i = (1..self.rim.len() - 1)
            .find(|&i| deg <= self.rim[i].0)
            .unwrap_or(self.rim.len() - 1);
        let ((a, ya), (b, yb)) = (self.rim[i - 1], self.rim[i]);
        ya + (yb - ya) * smoothstep(a, b, deg)
    }

    /// The direction `t` rad round the head (0 the front, + to the right)
    /// and `e` rad over the horizontal.
    fn towards(t: f32, e: f32) -> Vec3 {
        Vec3::new(e.cos() * t.sin(), e.sin(), -e.cos() * t.cos())
    }

    /// The shell's point `t` rad round the head and `y` m over the
    /// skull's centre.
    fn at_height(&self, skull: Vec3, t: f32, y: f32) -> (Vec3, f32) {
        let (mut lo, mut hi) = (-1.2f32, 1.2f32);
        for _ in 0..30 {
            let mid = 0.5 * (lo + hi);
            if self.point(Self::towards(t, mid)).y - skull.y < y {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        (self.point(Self::towards(t, lo)), lo)
    }

    /// The shell's point at (`a`, `s`): `a` from side to side (−1 the
    /// left edge, 0 the middle, 1 the right edge), `s` from the front edge
    /// (0) over the crown to the rear edge (1).
    pub fn at(&self, skull: Vec3, a: f32, s: f32) -> Vec3 {
        // The square onto the disc (its sides on the circle), the disc
        // onto the cap: the crown in the middle, the edge outside.
        let b = 2.0 * s - 1.0;
        let x = a * (1.0 - 0.5 * b * b).sqrt();
        let z = b * (1.0 - 0.5 * a * a).sqrt();
        let share = (x * x + z * z).sqrt();
        if share < 1e-5 {
            return self.point(Vec3::Y);
        }
        let t = x.atan2_st(-z);
        let (_, edge) = self.at_height(skull, t, self.rim_height(t) + LIP);
        self.point(Self::towards(t, FRAC_PI_2 - share * (FRAC_PI_2 - edge)))
    }
}

/// An opening in a road-style shell: an inlet with rounded ends inside
/// one lane.
#[derive(Debug, Clone, Copy)]
struct Vent {
    /// The lane (1 beside the middle one) on both sides.
    lane: usize,
    /// The columns it lies in (from, to).
    cols: (usize, usize),
    /// Its width at the front and at the back, as a share of the lane's.
    wide: (f32, f32),
}

const fn vent(lane: usize, from: usize, to: usize, front: f32, back: f32) -> Vent {
    Vent {
        lane,
        cols: (from, to),
        wide: (front, back),
    }
}

/// A road-style helmet: its shell, lanes and vents.
struct RoadStyle {
    dome: Dome,
    /// Where the lanes meet (half, from the middle's 0 to the edge's 1).
    lanes: &'static [f32],
    /// Where the columns meet, from the front edge (0) to the rear (1).
    cols: &'static [f32],
    vents: &'static [Vent],
}

/// The rim's cross-section: from the edge of the paint straight on down
/// round a dark lip, in under the shell to the head, up along it.
struct RimPoint {
    paint: Vec3,
    lip: Vec3,
    pad: Vec3,
    liner: Vec3,
}

/// An opening's outline on the shell, its smaller outline at the bottom.
struct Hole {
    top: Vec<Vec3>,
    bottom: [Vec3; 4],
}

impl RoadStyle {
    /// The lanes' borders from the left edge to the right one.
    fn across(&self) -> Vec<f32> {
        self.lanes[1..]
            .iter()
            .rev()
            .map(|a| -a)
            .chain(self.lanes.iter().copied())
            .collect()
    }

    /// The row of cells of `lane` on side `side` (−1 left, 1 right).
    fn row(&self, lane: usize, side: f32) -> usize {
        let half = self.lanes.len() - 1;
        if side > 0.0 {
            half + lane
        } else {
            half - 1 - lane
        }
    }

    /// The rim at the shell's edge point `p`.
    fn rim(&self, skull: Vec3, p: Vec3) -> RimPoint {
        let q = p - self.dome.centre;
        let t = q.x.atan2_st(-q.z);
        let y = self.dome.rim_height(t);
        let out = Vec3::new(t.sin(), 0.0, -t.cos());
        let (edge, _) = self.dome.at_height(skull, t, y);
        let inside = |y: f32| at_head(skull, self.dome.centre, out, y);
        RimPoint {
            paint: p,
            lip: edge - out * 0.0015,
            pad: inside(y + 0.0015),
            liner: inside(y + LINER) + out * 0.001,
        }
    }

    /// The opening `v` on side `side`.
    fn hole(&self, skull: Vec3, v: &Vent, side: f32) -> Hole {
        let (a0, a1) = (self.lanes[v.lane], self.lanes[v.lane + 1]);
        let (s0, s1) = (self.cols[v.cols.0], self.cols[v.cols.1]);
        // (u −1 … 1 across the lane, w 0 … 1 along it.)
        let p = |u: f32, w: f32| {
            let a = 0.5 * (a0 + a1) + 0.5 * u * (a1 - a0);
            self.dome.at(skull, side * a, s0 + w * (s1 - s0))
        };
        let long = p(0.0, 0.0).distance(p(0.0, 1.0));
        let across = |w: f32| p(-1.0, w).distance(p(1.0, w));
        // The ends stay `RIB` off the block's, rounded over a third of
        // the width.
        let (e0, e1) = (RIB / long, 1.0 - RIB / long);
        let (f, b) = v.wide;
        let (r0, r1) = (0.34 * f * across(e0) / long, 0.34 * b * across(e1) / long);
        let top = [
            (-0.45 * f, e0),
            (0.45 * f, e0),
            (f, e0 + r0),
            (b, e1 - r1),
            (0.45 * b, e1),
            (-0.45 * b, e1),
            (-b, e1 - r1),
            (-f, e0 + r0),
        ]
        .map(|(u, w)| p(u, w))
        .to_vec();
        let deep = |q: Vec3| vent_bottom(skull, q, self.dome.normal(q));
        let bottom = [
            (-0.72 * f, e0 + 0.6 * r0),
            (0.72 * f, e0 + 0.6 * r0),
            (0.72 * b, e1 - 0.6 * r1),
            (-0.72 * b, e1 - 0.6 * r1),
        ]
        .map(|(u, w)| deep(p(u, w)));
        Hole { top, bottom }
    }

    /// The shell's triangles and the dark ones of its openings.
    fn shell(&self, skull: Vec3) -> (Vec<Tri>, Vec<Tri>) {
        let grid: Vec<Vec<Vec3>> = self
            .across()
            .iter()
            .map(|a| {
                let at = |s: &f32| self.dome.at(skull, *a, *s);
                self.cols.iter().map(at).collect()
            })
            .collect();
        let mut open = Vec::new();
        for v in self.vents {
            for side in [-1.0f32, 1.0] {
                let r = self.row(v.lane, side);
                open.push(Opening {
                    rows: (r, r + 1),
                    cols: v.cols,
                    hole: self.hole(skull, v, side),
                });
            }
        }
        punched(&grid, &open, self.dome.centre)
    }

    /// Adds the shell with its openings and the rim round it.
    fn emit(&self, p: &mut Parts, skull: Vec3) {
        let (shell, dark) = self.shell(skull);
        let (verts, tris) = welded(&shell);
        let shaded: Vec<(Vec3, Vec3)> = verts.iter().map(|v| (*v, self.dome.normal(*v))).collect();
        p.slot(SHELL).add_shaded(&shaded, &tris);
        flat(p, INSIDE, &dark);
        let edge = self.edge(skull);
        let rim: Vec<RimPoint> = edge.iter().map(|e| self.rim(skull, *e)).collect();
        emit_rim(p, &rim, true, self.dome.centre);
    }

    /// The shell's edge, once round the head.
    fn edge(&self, skull: Vec3) -> Vec<Vec3> {
        let across = self.across();
        let (rows, cols) = (across.len() - 1, self.cols.len() - 1);
        let at = |r: usize, c: usize| self.dome.at(skull, across[r], self.cols[c]);
        (0..rows)
            .map(|r| at(r, 0))
            .chain((0..cols).map(|c| at(rows, c)))
            .chain((1..=rows).rev().map(|r| at(r, cols)))
            .chain((1..=cols).rev().map(|c| at(0, c)))
            .collect()
    }

    /// The outer surface as if it had no openings.
    fn closed(&self, skull: Vec3) -> Vec<Tri> {
        let shut = RoadStyle {
            dome: self.dome,
            lanes: self.lanes,
            cols: self.cols,
            vents: &[],
        };
        shut.shell(skull).0
    }
}

/// A triangle as its corners.
type Tri = [Vec3; 3];
/// Triangles with their paint slots.
type Skin = Vec<(&'static str, Tri)>;
/// A slot's own vertices (position, normal), their numbers in the whole
/// skin and its triangles.
type SlotMesh = (Vec<(Vec3, Vec3)>, HashMap<u32, u32>, Vec<[u32; 3]>);

/// An opening in a grid of points: the cells it replaces and its hole.
struct Opening {
    rows: (usize, usize),
    cols: (usize, usize),
    hole: Hole,
}

/// The surface over a grid of points, seen from outside of `centre`: its
/// triangles with the openings cut in, and the openings' walls and
/// bottoms.
fn punched(grid: &[Vec<Vec3>], open: &[Opening], centre: Vec3) -> (Vec<Tri>, Vec<Tri>) {
    let (rows, cols) = (grid.len() - 1, grid[0].len() - 1);
    let (mut skin, mut dark) = (Vec::new(), Vec::new());
    let outwards = |t: Tri| facing(t, middle(&t) - centre);
    for r in 0..rows {
        for c in 0..cols {
            let inside = |o: &Opening| {
                (o.rows.0..o.rows.1).contains(&r) && (o.cols.0..o.cols.1).contains(&c)
            };
            if open.iter().any(inside) {
                continue;
            }
            let [a, b, d, e] = [
                grid[r][c],
                grid[r][c + 1],
                grid[r + 1][c],
                grid[r + 1][c + 1],
            ];
            // (The shorter diagonal.)
            let two = if a.distance(e) < b.distance(d) - 1e-5 {
                [[a, b, e], [a, e, d]]
            } else {
                [[a, b, d], [b, e, d]]
            };
            skin.extend(two.into_iter().filter(solid));
        }
    }
    // (All cells run the same way round: turned together.)
    let sum: f32 = skin
        .iter()
        .map(|t: &Tri| (t[1] - t[0]).cross(t[2] - t[0]).dot(middle(t) - centre))
        .sum();
    if sum < 0.0 {
        for t in &mut skin {
            t.swap(1, 2);
        }
    }
    for o in open {
        let ((r0, r1), (c0, c1)) = (o.rows, o.cols);
        let mut border: Vec<Vec3> = (c0..c1).map(|c| grid[r0][c]).collect();
        border.extend((r0..r1).map(|r| grid[r][c1]));
        border.extend((c0 + 1..=c1).rev().map(|c| grid[r1][c]));
        border.extend((r0 + 1..=r1).rev().map(|r| grid[r][c0]));
        let hole = &o.hole;
        let mouth = middle(&hole.top);
        // Both loops the same way round.
        let turn = |q: &[Vec3]| {
            let m = middle(q);
            (0..q.len())
                .map(|k| (q[k] - m).cross(q[(k + 1) % q.len()] - m))
                .sum::<Vec3>()
        };
        if turn(&border).dot(turn(&hole.top)) < 0.0 {
            border.reverse();
        }
        skin.extend(stitch(&border, &hole.top).into_iter().map(outwards));
        // The walls face the opening's middle, the bottom out.
        dark.extend(
            stitch(&hole.top, &hole.bottom)
                .into_iter()
                .map(|t| facing(t, mouth - middle(&t))),
        );
        let [a, b, c, d] = hole.bottom;
        let out = mouth - middle(&hole.bottom);
        dark.extend([facing([a, b, c], out), facing([a, c, d], out)]);
    }
    (skin, dark)
}

/// Takes a grid's corner `at` off a surface: its cell keeps only the
/// triangle over the other three points.
fn cut_corner(tris: &mut Vec<Tri>, at: Vec3) {
    let with: Vec<Tri> = tris.iter().filter(|t| t.contains(&at)).copied().collect();
    tris.retain(|t| !t.contains(&at));
    if let [a, b] = with[..] {
        // (Both share the diagonal from the corner: a's own point is
        // taken over by b's.)
        if let Some(own) = b.iter().find(|p| !a.contains(p)) {
            tris.push(a.map(|p| if p == at { *own } else { p }));
        }
    }
}

/// Whether a triangle has an area.
fn solid(t: &Tri) -> bool {
    (t[1] - t[0]).cross(t[2] - t[0]).length_squared() > 1e-14
}

/// The triangles over shared points (corners at the same place are one).
fn welded(tris: &[Tri]) -> (Vec<Vec3>, Vec<[u32; 3]>) {
    let mut ids: HashMap<[i32; 3], u32> = HashMap::new();
    let mut verts = Vec::new();
    let out = tris
        .iter()
        .map(|t| {
            t.map(|q| {
                let key = (q * 1e5).round().as_ivec3().to_array();
                *ids.entry(key).or_insert_with(|| {
                    verts.push(q);
                    verts.len() as u32 - 1
                })
            })
        })
        .collect();
    (verts, out)
}

/// Adds a helmet's rim: the lip, the pad in under the shell and the liner
/// up along the head (`closed`: the last point joins the first).
fn emit_rim(p: &mut Parts, rim: &[RimPoint], closed: bool, centre: Vec3) {
    let (mut lip, mut liner) = (Vec::new(), Vec::new());
    let n = rim.len();
    for k in 0..if closed { n } else { n - 1 } {
        let (a, b) = (&rim[k], &rim[(k + 1) % n]);
        let quad = |p: Vec3, q: Vec3, r: Vec3, s: Vec3, to: Vec3| {
            [facing([p, q, r], to), facing([q, s, r], to)]
                .into_iter()
                .filter(solid)
        };
        let out = (a.lip + b.lip - 2.0 * centre) * Vec3::new(1.0, 0.0, 1.0);
        lip.extend(quad(a.paint, b.paint, a.lip, b.lip, out));
        lip.extend(quad(a.lip, b.lip, a.pad, b.pad, Vec3::NEG_Y));
        liner.extend(quad(a.pad, b.pad, a.liner, b.liner, -out));
    }
    flat(p, DETAIL, &lip);
    flat(p, INSIDE, &liner);
}

/// The point `y` m over the skull's centre on the way `out` from the
/// upright axis through `c`, [`PAD_GAP`] off the skin.
fn at_head(skull: Vec3, c: Vec3, out: Vec3, y: f32) -> Vec3 {
    let axis = Vec3::new(c.x, skull.y + y, c.z);
    axis + out * (crate::hair::Head::get().reach(axis, out) + PAD_GAP)
}

/// The bottom of an opening under the shell's point `q` with the normal
/// `n`: [`VENT_DEPTH`] deep, or as deep as the hair leaves room.
fn vent_bottom(skull: Vec3, q: Vec3, n: Vec3) -> Vec3 {
    let d = (q - skull).normalize();
    let room = (q - skull).length() - crate::hair::Head::get().smooth(d, false) - HAIR_ROOM;
    q - n * VENT_DEPTH.min(room)
}

/// Fills the ring between two loops of points that run the same way round
/// (`outer` round `inner`). The
/// loops are walked together, each step the shorter of the two next edges.
fn stitch(outer: &[Vec3], inner: &[Vec3]) -> Vec<Tri> {
    let (n, m) = (outer.len(), inner.len());
    // The start: the inner loop's first point and the outer one's nearest.
    let near = (0..n)
        .min_by(|a, b| {
            outer[*a]
                .distance(inner[0])
                .total_cmp(&outer[*b].distance(inner[0]))
        })
        .unwrap_or(0);
    let (mut i, mut k) = (0, 0);
    let mut out = Vec::with_capacity(n + m);
    while i < n || k < m {
        let (a, b) = ((near + i) % n, k % m);
        let (a1, b1) = ((near + i + 1) % n, (k + 1) % m);
        let step =
            k == m || (i < n && outer[a1].distance(inner[b]) <= outer[a].distance(inner[b1]));
        if step {
            out.push([outer[a], outer[a1], inner[b]]);
            i += 1;
        } else {
            out.push([outer[a], inner[b1], inner[b]]);
            k += 1;
        }
    }
    out
}

/// The middle of some points.
fn middle(q: &[Vec3]) -> Vec3 {
    q.iter().sum::<Vec3>() / q.len() as f32
}

/// The triangle wound so that it faces `to`.
fn facing([a, b, c]: [Vec3; 3], to: Vec3) -> [Vec3; 3] {
    if (b - a).cross(c - a).dot(to) < 0.0 {
        [a, c, b]
    } else {
        [a, b, c]
    }
}

/// Adds flat triangles to a slot.
fn flat(p: &mut Parts, slot: &'static str, tris: &[[Vec3; 3]]) {
    let verts: Vec<Vec3> = tris.iter().flatten().copied().collect();
    let ids: Vec<[u32; 3]> = (0..tris.len() as u32)
        .map(|k| [3 * k, 3 * k + 1, 3 * k + 2])
        .collect();
    p.slot(slot).add_flat(&verts, &ids);
}

fn road_style(h: Helmet, skull: Vec3) -> RoadStyle {
    let dome = Dome {
        centre: skull + Vec3::new(0.0, 0.0, 0.008),
        width: 0.100,
        taper: 0.12,
        up: 0.128,
        down: 0.115,
        front: 0.121,
        back: 0.134,
        rim: RIM_LINE,
    };
    const LANES: [f32; 6] = [0.0, 0.14, 0.38, 0.6, 0.8, 1.0];
    match h {
        Helmet::Light => RoadStyle {
            dome: Dome {
                back: 0.130,
                ..dome
            },
            lanes: &[0.0, 0.13, 0.37, 0.6, 0.82, 1.0],
            cols: &[0.0, 0.07, 0.21, 0.35, 0.49, 0.63, 0.78, 0.92, 1.0],
            vents: const {
                &[
                    vent(1, 1, 3, 0.6, 0.6),
                    vent(1, 3, 5, 0.6, 0.6),
                    vent(1, 5, 7, 0.6, 0.56),
                    vent(2, 1, 3, 0.7, 0.76),
                    vent(2, 3, 5, 0.76, 0.76),
                    vent(2, 5, 7, 0.76, 0.6),
                    vent(3, 2, 5, 0.6, 0.6),
                ]
            },
        },
        Helmet::AeroRoad => RoadStyle {
            dome: Dome {
                width: 0.0985,
                taper: 0.2,
                up: 0.126,
                back: 0.146,
                ..dome
            },
            lanes: &LANES,
            cols: &[
                0.0, 0.08, 0.18, 0.29, 0.41, 0.53, 0.65, 0.76, 0.86, 0.94, 1.0,
            ],
            vents: const {
                &[
                    vent(1, 1, 3, 0.5, 0.34),
                    vent(2, 1, 3, 0.44, 0.3),
                    vent(1, 7, 9, 0.34, 0.5),
                ]
            },
        },
        _ => RoadStyle {
            dome,
            lanes: &LANES,
            cols: &[0.0, 0.07, 0.2, 0.33, 0.46, 0.58, 0.7, 0.81, 0.92, 1.0],
            vents: const {
                &[
                    vent(1, 1, 4, 0.72, 0.62),
                    vent(1, 5, 8, 0.6, 0.72),
                    vent(2, 1, 3, 0.7, 0.62),
                    vent(2, 4, 7, 0.6, 0.7),
                    vent(3, 2, 4, 0.6, 0.5),
                ]
            },
        },
    }
}

/// The far LOD's lanes (half) and columns of a road-style shell.
const FAR_LANES: [f32; 3] = [0.0, 0.5, 1.0];
const FAR_COLS: [f32; 5] = [0.0, 0.24, 0.52, 0.77, 1.0];

/// A road helmet's edge round the head: over the forehead about two
/// fingers above the brows, close above the ears, a little lower behind
/// them and over the back of the head.
const RIM_LINE: [(f32, f32); 7] = [
    (0.0, 0.047),
    (38.0, 0.044),
    (62.0, 0.032),
    (88.0, 0.023),
    (112.0, 0.012),
    (145.0, -0.010),
    (180.0, -0.015),
];

/// The time-trial helmet's sections from the front to the tail (relative
/// to the skull's centre): z, top, bottom, half width.
const TT_RINGS: [(f32, f32, f32, f32); 11] = [
    (-0.124, 0.072, -0.044, 0.056),
    (-0.104, 0.100, -0.064, 0.082),
    (-0.072, 0.121, -0.080, 0.0975),
    (-0.030, 0.131, -0.110, 0.103),
    (0.015, 0.130, -0.125, 0.102),
    (0.060, 0.118, -0.120, 0.095),
    (0.100, 0.097, -0.105, 0.082),
    (0.132, 0.068, -0.071, 0.066),
    (0.168, 0.028, -0.070, 0.046),
    (0.204, -0.018, -0.071, 0.027),
    (0.232, -0.048, -0.075, 0.013),
];
/// The front's profile in the middle: height, z.
const TT_FRONT: [(f32, f32); 7] = [
    (-0.064, -0.106),
    (-0.044, -0.126),
    (-0.015, -0.136),
    (0.012, -0.138),
    (0.040, -0.134),
    (0.072, -0.1245),
    (0.100, -0.105),
];
const TT_TIP: Vec3 = Vec3::new(0.0, -0.066, 0.247);
/// The visor ends at this section; the opening for the neck behind this
/// one: from there on the tail is closed below.
const TT_VISOR: usize = 3;
const TT_NECK: usize = 6;
/// The visor's upper edge and the shell's lower one (z, height).
const TT_BROW: [(f32, f32); 3] = [(-0.138, 0.058), (-0.104, 0.056), (-0.030, 0.034)];
const TT_EDGE: [(f32, f32); 5] = [
    (-0.138, -0.036),
    (-0.104, -0.037),
    (-0.030, -0.052),
    (0.030, -0.060),
    (0.100, -0.056),
];
/// How far the tail is turned down about the skull's centre (rad; < 0:
/// up): tuned so it runs along the rider's back in the TT position.
pub const TT_DROOP: f32 = -0.05;
/// How far the pad behind the neck ends off it (m; besides [`PAD_GAP`]).
const TT_HOLLOW: f32 = 0.034;
/// Where its straps leave the shell in front of and behind the ear.
const TT_STRAPS: [Vec3; 2] = [
    Vec3::new(0.082, -0.042, -0.026),
    Vec3::new(0.080, -0.050, 0.045),
];

/// The line through `pts` at `x`.
fn along(pts: &[(f32, f32)], x: f32) -> f32 {
    let i = (1..pts.len() - 1)
        .find(|&i| x <= pts[i].0)
        .unwrap_or(pts.len() - 1);
    let ((a, ya), (b, yb)) = (pts[i - 1], pts[i]);
    ya + (yb - ya) * ((x - a) / (b - a)).clamp(0.0, 1.0)
}

/// The time-trial helmet's points: one row per section, from the middle
/// line of the front (a row of its own) to the tail's tip; in a row from
/// the lower edge on the left over the visor's upper edge (`low` columns
/// on) and the top (`high` columns on) to the lower edge on the right.
fn tt_points(skull: Vec3, rings: &[usize], low: usize, high: usize) -> Vec<Vec<Vec3>> {
    let turn = |q: Vec3| {
        let a = TT_DROOP * smoothstep(0.0, 0.25, q.z);
        skull + Quat::from_rotation_x(a) * q
    };
    let n = low + high;
    // A row's right half, from the edge up to the middle.
    let row = |f: &dyn Fn(usize) -> Vec3| -> Vec<Vec3> {
        let half: Vec<Vec3> = (0..=n).map(f).collect();
        let left = half.iter().map(|q| Vec3::new(-q.x, q.y, q.z));
        left.chain(half.iter().rev().skip(1).copied())
            .map(turn)
            .collect()
    };
    let share = |k: usize, lo: f32, brow: f32, hi: f32| {
        if k <= low {
            lo + (brow - lo) * k as f32 / low as f32
        } else {
            brow + (hi - brow) * (k - low) as f32 / high as f32
        }
    };
    let mut rows = vec![row(&|k| {
        let y = share(k, TT_EDGE[0].1, TT_BROW[0].1, 0.068);
        Vec3::new(0.0, y, along(&TT_FRONT, y))
    })];
    for &i in rings {
        let (z, top, bottom, wide) = TT_RINGS[i];
        let (cy, hh) = (0.5 * (top + bottom), 0.5 * (top - bottom));
        let angle = |y: f32| ((y - cy) / hh).clamp(-1.0, 1.0).asin_st();
        let edge = if i <= TT_NECK {
            angle(along(&TT_EDGE, z))
        } else {
            -FRAC_PI_2
        };
        let brow = if i <= TT_VISOR {
            angle(along(&TT_BROW, z))
        } else {
            // (Behind the visor evenly round.)
            edge + (FRAC_PI_2 - edge) * low as f32 / n as f32
        };
        rows.push(row(&|k| {
            let t = share(k, edge, brow, FRAC_PI_2);
            let x = if k == n { 0.0 } else { wide * t.cos() };
            Vec3::new(x, cy + hh * t.sin(), z)
        }));
    }
    rows.push(row(&|_| TT_TIP));
    rows
}

const TT_LOW: usize = 3;
const TT_HIGH: usize = 4;
/// Its two intakes over the brow: the sections and the column (from the
/// left edge) they lie in.
const TT_INTAKE: ((usize, usize), usize) = ((2, 4), TT_LOW + 2);

/// The time-trial helmet's shell and visor up close (`open`: with the
/// intakes cut in): triangles with their slot, and the intakes' dark ones.
fn tt_skin(skull: Vec3, open: bool) -> (Skin, Vec<Tri>, Vec<Vec<Vec3>>) {
    let rows = tt_points(
        skull,
        &(0..TT_RINGS.len()).collect::<Vec<_>>(),
        TT_LOW,
        TT_HIGH,
    );
    let cols = rows[0].len() - 1;
    let ((r0, r1), left) = TT_INTAKE;
    let hole = |c: usize| {
        let (a, b) = (&rows[r0], &rows[r1]);
        let mid = &rows[(r0 + r1) / 2];
        // (u across, w along, over the two sections' cells.)
        let at = |u: f32, w: f32| {
            let on = |r: &[Vec3]| r[c].lerp(r[c + 1], 0.5 + 0.5 * u);
            if w < 0.5 {
                on(a).lerp(on(mid), 2.0 * w)
            } else {
                on(mid).lerp(on(b), 2.0 * w - 1.0)
            }
        };
        let top: Vec<Vec3> = [
            (-0.3, 0.1),
            (0.3, 0.1),
            (0.62, 0.24),
            (0.55, 0.7),
            (0.2, 0.86),
            (-0.2, 0.86),
            (-0.55, 0.7),
            (-0.62, 0.24),
        ]
        .map(|(u, w)| at(u, w))
        .to_vec();
        let n = (b[c] - a[c + 1]).cross(b[c + 1] - a[c]).normalize();
        let n = if n.dot(a[c] - skull) < 0.0 { -n } else { n };
        let bottom = [(-0.45, 0.2), (0.45, 0.2), (0.4, 0.76), (-0.4, 0.76)]
            .map(|(u, w)| vent_bottom(skull, at(u, w), n));
        Hole { top, bottom }
    };
    let openings: Vec<Opening> = [left, cols - 1 - left]
        .into_iter()
        .filter(|_| open)
        .map(|c| Opening {
            rows: (r0, r1),
            cols: (c, c + 1),
            hole: hole(c),
        })
        .collect();
    // The visor and the shell apart: the same grid, other cells.
    let centre = skull + Vec3::new(0.0, 0.0, 0.02);
    let mut skin = Vec::new();
    let visor = TT_VISOR + 1;
    let strip = |lo: usize, hi: usize, r0: usize, r1: usize| -> Vec<Vec<Vec3>> {
        rows[r0..=r1].iter().map(|r| r[lo..=hi].to_vec()).collect()
    };
    for (lo, hi) in [(0, TT_LOW), (cols - TT_LOW, cols)] {
        let (lens, _) = punched(&strip(lo, hi, 0, visor), &[], centre);
        skin.extend(lens.into_iter().map(|t| (LENS, t)));
        let (side, _) = punched(&strip(lo, hi, visor, rows.len() - 1), &[], centre);
        skin.extend(side.into_iter().map(|t| (SHELL, t)));
    }
    let top = strip(TT_LOW, cols - TT_LOW, 0, rows.len() - 1);
    let moved: Vec<Opening> = openings
        .into_iter()
        .map(|o| Opening {
            cols: (o.cols.0 - TT_LOW, o.cols.1 - TT_LOW),
            ..o
        })
        .collect();
    let (top, dark) = punched(&top, &moved, centre);
    skin.extend(top.into_iter().map(|t| (SHELL, t)));
    (skin, dark, rows)
}

/// The time-trial helmet's outer surface, the intakes closed.
fn tt_closed(skull: Vec3) -> Skin {
    tt_skin(skull, false).0
}

/// Adds a skin in several slots, lit as one smooth surface.
fn emit_skin(p: &mut Parts, skin: &[(&'static str, Tri)]) -> Vec<(Vec3, Vec3)> {
    let tris: Vec<Tri> = skin.iter().map(|(_, t)| *t).collect();
    let (verts, ids) = welded(&tris);
    let mut normals = vec![Vec3::ZERO; verts.len()];
    for t in &ids {
        let [a, b, c] = t.map(|i| verts[i as usize]);
        let n = (b - a).cross(c - a);
        for i in t {
            normals[*i as usize] += n;
        }
    }
    let all: Vec<(Vec3, Vec3)> = verts
        .iter()
        .zip(&normals)
        .map(|(v, n)| (*v, n.normalize_or(Vec3::Y)))
        .collect();
    let mut by_slot: BTreeMap<&'static str, SlotMesh> = BTreeMap::new();
    for ((slot, _), t) in skin.iter().zip(&ids) {
        let (own, map, out) = by_slot.entry(slot).or_default();
        out.push(t.map(|i| {
            *map.entry(i).or_insert_with(|| {
                own.push(all[i as usize]);
                own.len() as u32 - 1
            })
        }));
    }
    for (slot, (own, _, out)) in &by_slot {
        p.slot(slot).add_shaded(own, out);
    }
    all
}

/// Adds the time-trial helmet: shell and visor (its inner side dark), the
/// intakes and the rim from the visor round the neck.
fn tt_emit(p: &mut Parts, skull: Vec3, detail: Detail) {
    if detail == Detail::Low {
        let centre = skull + Vec3::new(0.0, 0.0, 0.02);
        let rows = tt_points(skull, &[1, TT_VISOR, 7], 1, 2);
        let cols = rows[0].len() - 1;
        let part = |lo: usize, hi: usize, r0: usize, r1: usize| {
            let grid: Vec<Vec<Vec3>> = rows[r0..=r1].iter().map(|r| r[lo..=hi].to_vec()).collect();
            punched(&grid, &[], centre).0
        };
        let last = rows.len() - 1;
        let mut skin = Skin::new();
        for (lo, hi) in [(0, 1), (cols - 1, cols)] {
            skin.extend(part(lo, hi, 0, 2).into_iter().map(|t| (LENS, t)));
            skin.extend(part(lo, hi, 2, last).into_iter().map(|t| (SHELL, t)));
        }
        skin.extend(part(1, cols - 1, 0, last).into_iter().map(|t| (SHELL, t)));
        emit_skin(p, &skin);
        return;
    }
    let (skin, dark, rows) = tt_skin(skull, true);
    emit_skin(p, &skin);
    flat(p, INSIDE, &dark);
    let back: Vec<Tri> = skin
        .iter()
        .filter(|(slot, _)| *slot == LENS)
        .map(|(_, [a, b, c])| {
            let n = (b - a).cross(c - a).normalize_or(Vec3::Y) * 0.0015;
            [a - n, c - n, b - n]
        })
        .collect();
    flat(p, INSIDE, &back);
    // The edge from the visor's end on the left round the neck to the
    // right (row 0 is the front's middle line).
    let sides = TT_VISOR + 1..=TT_NECK + 1;
    let cols = rows[0].len() - 1;
    let edge = sides
        .clone()
        .map(|r| rows[r][0])
        .chain([rows[TT_NECK + 2][0]])
        .chain(sides.rev().map(|r| rows[r][cols]));
    let centre = skull + Vec3::new(0.0, 0.0, 0.008);
    let rim: Vec<RimPoint> = edge
        .map(|q| {
            let out = ((q - centre) * Vec3::new(1.0, 0.0, 1.0)).normalize_or(Vec3::Z);
            let y = q.y - skull.y;
            // Behind the neck a hollow for tails, braids and buns: the
            // pad ends off the neck, the liner rises to the head.
            let hollow = smoothstep(0.045, 0.1, q.z - skull.z);
            let pad = at_head(skull, centre, out, y - 0.002) + out * (TT_HOLLOW * hollow);
            let up = y + LINER + (-0.038 - y - LINER) * hollow;
            RimPoint {
                paint: q,
                lip: q - Vec3::Y * 0.004 - out * 0.002,
                pad,
                // (Few points round the neck: room for the head between.)
                liner: at_head(skull, centre, out, up) + out * (0.001 + 0.006 * hollow),
            }
        })
        .collect();
    // (Its two ends behind the visor closed.)
    for e in [&rim[0], &rim[rim.len() - 1]] {
        let ends = [[e.paint, e.lip, e.pad], [e.paint, e.pad, e.liner]];
        flat(p, DETAIL, &ends.map(|t| facing(t, Vec3::NEG_Z)));
    }
    emit_rim(p, &rim, false, centre);
}
/// The red fedora's measures (m, relative to the skull's centre; spec 4C
/// *Free kit items*).
pub mod fedora {
    /// The band's ellipse: half width (x) and half depth (z), its centre's
    /// z (a little behind the skull's centre).
    pub const BAND_HALF: (f32, f32) = (0.094, 0.116);
    pub const BAND_Z: f32 = 0.006;
    /// The band's lower edge (where the brim meets the crown): at the
    /// sides, and how much higher at the front / lower at the back.
    pub const BAND_Y: f32 = 0.029;
    pub const BAND_TILT: f32 = 0.007;
    /// The band's height and how far it stands out of the crown.
    pub const BAND_H: f32 = 0.024;
    pub const BAND_OUT: f32 = 0.0015;
    /// The crown's top (at the sides of the crease), a little lower at
    /// the front.
    pub const TOP: f32 = 0.143;
    pub const TOP_TILT: f32 = 0.003;
    /// How much the crown narrows from the band to the top (share).
    pub const TAPER: f32 = 0.09;
    /// The rounding of the crown's shoulder: up (m) and in (share).
    pub const SHOULDER: (f32, f32) = (0.022, 0.21);
    /// The centre crease: its depth and half width (m).
    pub const CREASE: (f32, f32) = (0.017, 0.026);
    /// The pinch at the front: how far in (share), at which angle from
    /// the front (rad) and how wide (rad).
    pub const PINCH: (f32, f32, f32) = (0.14, 0.62, 0.32);
    /// The brim: width, thickness; how far its edge turns up at the back
    /// and at the sides, down at the front.
    pub const BRIM: f32 = 0.052;
    pub const BRIM_THICK: f32 = 0.004;
    pub const BRIM_UP_BACK: f32 = 0.02;
    pub const BRIM_UP_SIDES: f32 = 0.005;
    pub const BRIM_DOWN_FRONT: f32 = 0.007;
    /// The sweatband inside the crown: how far inside the band and how
    /// high.
    pub const SWEATBAND: (f32, f32) = (0.003, 0.014);
    /// Points round the hat: up close and in the far LOD.
    pub const SIDES: usize = 24;
    pub const SIDES_FAR: usize = 8;
}

/// The band's lower edge over the skull's centre at angle `t` round the
/// hat (0: the front).
fn fedora_band_y(t: f32) -> f32 {
    fedora::BAND_Y + fedora::BAND_TILT * t.cos()
}

/// The point of the band's ellipse at angle `t`, scaled by `s` and moved
/// `d` (m) out along its normal, at height `y` (relative to the skull).
fn fedora_at(t: f32, s: f32, d: f32, y: f32) -> Vec3 {
    let (a, b) = fedora::BAND_HALF;
    let (st, ct) = t.sin_cos();
    let n = Vec2::new(st / a, -ct / b).normalize();
    Vec3::new(
        a * s * st + n.x * d,
        y,
        fedora::BAND_Z - b * s * ct + n.y * d,
    )
}

/// How far the brim rises over the band's edge `f` of the way out (from
/// 0 to 1) at angle `t`: turned up at the back and a little at the
/// sides, snapped down at the front.
fn fedora_lift(t: f32, f: f32) -> f32 {
    let c = t.cos();
    let back = smoothstep(0.0, 1.0, -c);
    let front = smoothstep(0.2, 1.0, c);
    f * f * (fedora::BRIM_UP_BACK * back + fedora::BRIM_UP_SIDES * (1.0 - back) * (1.0 - front))
        - fedora::BRIM_DOWN_FRONT * f * front
}

/// A point of the crown at angle `t`: `s` the band's scale, `y` the
/// height over the skull's centre before the crease, `top` how much of
/// the crease and `up` how much of the pinch it takes (0 – 1).
fn fedora_crown(t: f32, s: f32, y: f32, top: f32, up: f32) -> Vec3 {
    let a = (t + PI).rem_euclid(TAU) - PI;
    let (depth, along, width) = fedora::PINCH;
    let pinch = depth * (-((a.abs() - along) / width).powi(2)).exp() * up;
    let mut p = fedora_at(t, s * (1.0 - pinch), 0.0, y);
    let (crease, half) = fedora::CREASE;
    let zr = ((p.z - fedora::BAND_Z) / fedora::BAND_HALF.1).abs();
    let w = (-(p.x / half).powi(2)).exp() * (1.0 - smoothstep(0.5, 0.95, zr));
    p.y -= crease * w * top;
    p
}

/// The rows of the red fedora (relative to the skull's centre) and the
/// rows (index of a cell's lower row) painted [`DETAIL`]: up close the
/// sweatband, the brim's underside, edge and top, the band, the crown
/// with its shoulder and top to the middle; far away the brim and the
/// crown alone.
fn fedora_rows(detail: Detail) -> (Vec<Vec<Vec3>>, Vec<usize>) {
    use fedora::*;
    let hi = detail == Detail::High;
    let n = if hi { SIDES } else { SIDES_FAR };
    let ts: Vec<f32> = (0..n).map(|k| TAU * k as f32 / n as f32).collect();
    let row = |f: &dyn Fn(f32) -> Vec3| ts.iter().map(|&t| f(t)).collect::<Vec<Vec3>>();
    let top_y = |t: f32| TOP - TOP_TILT * t.cos();
    let (rise, inset) = SHOULDER;
    // The wall's scale at height y (narrowing to the top).
    let wall = |t: f32, y: f32| {
        let yb = fedora_band_y(t);
        1.0 - TAPER * ((y - yb) / (top_y(t) - yb)).clamp(0.0, 1.0)
    };
    let up = |t: f32, y: f32| {
        let yb = fedora_band_y(t);
        smoothstep(0.25, 1.0, (y - yb) / (top_y(t) - yb))
    };
    let shoulder = |t: f32, phi: f32| {
        let y = top_y(t) - rise + rise * phi.sin();
        let s = wall(t, top_y(t) - rise) - inset * (1.0 - phi.cos());
        fedora_crown(t, s, y, phi.sin(), up(t, y))
    };
    let flat = |t: f32, k: f32| {
        let s = (wall(t, top_y(t) - rise) - inset) * k;
        fedora_crown(t, s, top_y(t), 1.0, 1.0)
    };
    let mut rows: Vec<Vec<Vec3>> = Vec::new();
    let mut dark = Vec::new();
    if hi {
        let (sin, sh) = SWEATBAND;
        rows.push(row(&|t| fedora_at(t, 1.0, -sin, fedora_band_y(t) + sh)));
        dark.push(rows.len() - 1);
        rows.push(row(&|t| {
            fedora_at(t, 1.0, -sin, fedora_band_y(t) - BRIM_THICK)
        }));
        rows.push(row(&|t| {
            fedora_at(
                t,
                1.0,
                0.5 * BRIM,
                fedora_band_y(t) + fedora_lift(t, 0.5) - BRIM_THICK,
            )
        }));
        rows.push(row(&|t| {
            fedora_at(
                t,
                1.0,
                BRIM,
                fedora_band_y(t) + fedora_lift(t, 1.0) - BRIM_THICK,
            )
        }));
        rows.push(row(&|t| {
            fedora_at(t, 1.0, BRIM, fedora_band_y(t) + fedora_lift(t, 1.0))
        }));
        rows.push(row(&|t| {
            fedora_at(t, 1.0, 0.5 * BRIM, fedora_band_y(t) + fedora_lift(t, 0.5))
        }));
        rows.push(row(&|t| fedora_at(t, 1.0, 0.0, fedora_band_y(t))));
        // The band: out of the crown, up its wall, back in.
        for dy in [0.0008, BAND_H] {
            dark.push(rows.len() - 1);
            rows.push(row(&|t| {
                let y = fedora_band_y(t) + dy;
                fedora_at(t, wall(t, y), BAND_OUT, y)
            }));
        }
        dark.push(rows.len() - 1);
        rows.push(row(&|t| {
            let y = fedora_band_y(t) + BAND_H + 0.001;
            fedora_at(t, wall(t, y), 0.0, y)
        }));
        // The wall up to the shoulder.
        rows.push(row(&|t| {
            let y = 0.5 * (fedora_band_y(t) + BAND_H + top_y(t) - rise);
            fedora_crown(t, wall(t, y), y, 0.0, up(t, y))
        }));
        for phi in [0.0, PI / 6.0, PI / 3.0, FRAC_PI_2] {
            rows.push(row(&|t| shoulder(t, phi)));
        }
        rows.push(row(&|t| flat(t, 0.6)));
        rows.push(row(&|t| flat(t, 0.28)));
    } else {
        rows.push(row(&|t| {
            fedora_at(t, 1.0, 0.0, fedora_band_y(t) - BRIM_THICK)
        }));
        rows.push(row(&|t| {
            fedora_at(
                t,
                1.0,
                BRIM,
                fedora_band_y(t) + fedora_lift(t, 1.0) - 0.5 * BRIM_THICK,
            )
        }));
        rows.push(row(&|t| fedora_at(t, 1.0, 0.0, fedora_band_y(t))));
        rows.push(row(&|t| shoulder(t, FRAC_PI_2 * 0.5)));
    }
    // The middle of the top, in the crease.
    let mid = fedora_crown(0.0, 0.0, TOP, 1.0, 0.0);
    rows.push(vec![mid; n]);
    (rows, dark)
}

/// The red fedora's surface: one closed strip from the sweatband round
/// the brim and up the crown to the middle of its top (`skull`: the
/// skull's centre).
pub fn fedora_grid(skull: Vec3, detail: Detail) -> (Grid, Vec<usize>) {
    let (rows, dark) = fedora_rows(detail);
    let pts = rows
        .into_iter()
        .map(|r| r.into_iter().map(|p| skull + p).collect())
        .collect();
    (Grid { pts, wrap: true }, dark)
}

/// The bow on the band's left side: centre, half size, turn.
fn fedora_bow(skull: Vec3) -> (Vec3, Vec3, Quat) {
    let t = -FRAC_PI_2 - 0.45;
    let y = fedora_band_y(t) + 0.5 * fedora::BAND_H;
    let at = fedora_at(t, 1.0, fedora::BAND_OUT + 0.0022, y);
    let ahead = fedora_at(t + 0.01, 1.0, 0.0, y) - fedora_at(t - 0.01, 1.0, 0.0, y);
    let rot = Quat::from_rotation_arc(Vec3::Z, ahead.normalize());
    (skull + at, Vec3::new(0.0022, 0.0085, 0.011), rot)
}

/// The Christmas hat's measures (m, relative to the skull's centre; spec
/// 4C *Free kit items*).
pub mod christmas {
    /// The fur band's ellipse (half width, half depth, centre z), its
    /// lower edge at the sides and how much higher at the front.
    pub const BAND_HALF: (f32, f32) = (0.095, 0.116);
    pub const BAND_Z: f32 = 0.006;
    pub const BAND_Y: f32 = 0.027;
    pub const BAND_TILT: f32 = 0.007;
    /// The fur roll: its height and how far it stands out.
    pub const FUR_H: f32 = 0.04;
    pub const FUR_OUT: f32 = 0.014;
    /// The cone's centre line from the band's top (a cubic Bézier, the
    /// points relative to the band's centre): up over the head, then
    /// flopping over to the rider's right (+x) and down.
    pub const PATH: [[f32; 3]; 4] = [
        [0.0, 0.0, 0.0],
        [0.0, 0.13, 0.01],
        [0.07, 0.17, 0.03],
        [0.15, 0.07, 0.05],
    ];
    /// The cone's radius at its tip (m).
    pub const TIP: f32 = 0.006;
    /// The pompom's radius.
    pub const POMPOM: f32 = 0.024;
    /// The logo's width on the band's front and its tolerance.
    pub const LOGO_WIDTH: f32 = 0.085;
    pub const LOGO_TOL: f32 = 0.00035;
    /// The logo's triangles at most (on top of the hat's budget).
    pub const LOGO_TRIANGLES: usize = 1600;
    /// Points round the hat and rings along the cone: up close, far.
    pub const SIDES: usize = 20;
    pub const SIDES_FAR: usize = 8;
    pub const RINGS: usize = 10;
}

/// The fur band's lower edge at angle `t` (0: the front).
fn christmas_band_y(t: f32) -> f32 {
    christmas::BAND_Y + christmas::BAND_TILT * t.cos()
}

/// The point of the band's ellipse at angle `t`, moved `d` out along its
/// normal, at height `y`; and that normal.
fn christmas_at(t: f32, d: f32, y: f32) -> (Vec3, Vec3) {
    let (a, b) = christmas::BAND_HALF;
    let (st, ct) = t.sin_cos();
    let n = Vec2::new(st / a, -ct / b).normalize();
    (
        Vec3::new(a * st + n.x * d, y, christmas::BAND_Z - b * ct + n.y * d),
        Vec3::new(n.x, 0.0, n.y),
    )
}

/// The cone's centre line at `s` (0 – 1), relative to the skull.
fn christmas_path(s: f32) -> Vec3 {
    let p = christmas::PATH.map(Vec3::from);
    let v = 1.0 - s;
    let base = Vec3::new(0.0, christmas::BAND_Y + christmas::FUR_H, christmas::BAND_Z);
    base + p[0] * (v * v * v)
        + p[1] * (3.0 * v * v * s)
        + p[2] * (3.0 * v * s * s)
        + p[3] * (s * s * s)
}

/// The rows of the Christmas hat (relative to the skull's centre) and how
/// many of the first cells are fur: up close the lining inside the band,
/// the fur roll round and up its face, back in over its top, then the
/// cone's rings to the tip; far away the roll's face and the cone.
fn christmas_rows(detail: Detail) -> (Vec<Vec<Vec3>>, usize) {
    use christmas::*;
    let hi = detail == Detail::High;
    let n = if hi { SIDES } else { SIDES_FAR };
    let ts: Vec<f32> = (0..n).map(|k| TAU * k as f32 / n as f32).collect();
    let row = |f: &dyn Fn(f32) -> Vec3| ts.iter().map(|&t| f(t)).collect::<Vec<Vec3>>();
    let band = |d: f32, dy: f32| row(&|t| christmas_at(t, d, christmas_band_y(t) + dy).0);
    let mut rows = Vec::new();
    if hi {
        rows.push(band(-0.003, 0.012));
        rows.push(band(-0.003, 0.0));
        rows.push(band(0.006, -0.003));
        rows.push(band(FUR_OUT, 0.006));
        rows.push(band(FUR_OUT, FUR_H - 0.006));
        rows.push(band(0.006, FUR_H + 0.003));
    }
    let fur = if hi {
        let fur = rows.len();
        rows.push(band(0.0, FUR_H));
        fur
    } else {
        // Far away: the roll's face, then the cone.
        rows.push(band(FUR_OUT, 0.0));
        rows.push(band(FUR_OUT, FUR_H));
        1
    };
    // The cone: rings round its centre line, their frame carried along it
    // (no twist), shrinking to the tip; the band's tilt fades out.
    let (a0, b0) = BAND_HALF;
    let count = if hi { RINGS } else { 2 };
    let mut u = Vec3::X;
    for i in 1..=count {
        let s = i as f32 / count as f32;
        let tan =
            (christmas_path((s + 0.01).min(1.0)) - christmas_path((s - 0.01).max(0.0))).normalize();
        u = (u - tan * tan.dot(u)).normalize();
        let v = u.cross(tan);
        let k = (1.0 - s).powf(1.1);
        let (a, b) = (a0 * k + TIP * s, b0 * k + TIP * s);
        let c = christmas_path(s);
        rows.push(row(&|t| {
            let (st, ct) = t.sin_cos();
            c + u * (a * st) - v * (b * ct) + Vec3::Y * (BAND_TILT * ct * (1.0 - s).powi(2))
        }));
    }
    (rows, fur)
}

/// The Christmas hat's surface (`skull`: the skull's centre) and how
/// many of its first rows' cells are fur.
pub fn christmas_grid(skull: Vec3, detail: Detail) -> (Grid, usize) {
    let (rows, fur) = christmas_rows(detail);
    let pts = rows
        .into_iter()
        .map(|r| r.into_iter().map(|p| skull + p).collect())
        .collect();
    (Grid { pts, wrap: true }, fur)
}

/// The pompom at the cone's tip: centre and radius.
pub fn christmas_pompom(skull: Vec3) -> (Vec3, f32) {
    let tip = christmas_path(1.0);
    let dir = (christmas_path(1.0) - christmas_path(0.95)).normalize();
    (
        skull + tip + dir * 0.6 * christmas::POMPOM,
        christmas::POMPOM,
    )
}

/// The decal point on the fur band's face: `u` m along the band from the
/// front's middle (to the rider's left, the reader's right seen from the
/// front), `v` m up from the face's middle; and the face's normal. The
/// arc length round the band is measured, so the logo is not stretched.
fn christmas_band_point(u: f32, v: f32) -> (Vec3, Vec3) {
    use christmas::*;
    // θ for the arc length |u| from the front (the face is symmetric).
    let mut t = 0.0f32;
    let mut walked = 0.0f32;
    let step = 0.002f32;
    let at = |t: f32| christmas_at(t, FUR_OUT, 0.0).0;
    while walked < u.abs() {
        let d = at(t + step).distance(at(t));
        if walked + d >= u.abs() {
            t += step * (u.abs() - walked) / d;
            break;
        }
        walked += d;
        t += step;
    }
    // The reader's right seen from the front is the rider's left (−x).
    let t = -t * u.signum();
    let (p, n) = christmas_at(t, FUR_OUT, christmas_band_y(t) + 0.5 * FUR_H + v);
    (p, n)
}

/// The "newk it" logo on the band's front (near detail only): the dark
/// gap and the magenta letters of the artwork (its white outline is the
/// white fur), a fraction of a millimetre over the fur's face.
fn christmas_logo(p: &mut Parts, skull: Vec3) {
    let layers = crate::livery::logo_layers(christmas::LOGO_WIDTH, christmas::LOGO_TOL, false);
    for (k, (fill, flat)) in layers.iter().enumerate() {
        let slot = crate::livery::logo_slot(*fill);
        crate::livery::emit_mapped(p.slot(slot), flat, 0.0006 + 0.0005 * k as f32, |q| {
            let (at, n) = christmas_band_point(q.x, q.y);
            (skull + at, n)
        });
    }
}

/// The surface of hat `h` and its cells.
fn hat_surface(h: Helmet, skull: Vec3, detail: Detail) -> (Grid, CellFn) {
    if h == Helmet::ChristmasHat {
        let (grid, fur) = christmas_grid(skull, detail);
        return (
            grid,
            Box::new(move |r, _, _| Cell::Paint(if r < fur { FUR } else { FELT })),
        );
    }
    let (grid, dark) = fedora_grid(skull, detail);
    (
        grid,
        Box::new(move |r, _, _| Cell::Paint(if dark.contains(&r) { DETAIL } else { FELT })),
    )
}

/// The outer surface of helmet `h` up close, its openings closed, with
/// the paint slots: what nothing under the helmet may cross.
pub fn outer(h: Helmet, skull: Vec3) -> Vec<(&'static str, [Vec3; 3])> {
    if h.is_hat() {
        let (grid, cell) = hat_surface(h, skull, Detail::High);
        let tris = grid.triangles(skull, cell);
        return tris.into_iter().map(|t| (FELT, t)).collect();
    }
    if h == Helmet::TimeTrial {
        return tt_closed(skull);
    }
    let shell = road_style(h, skull).closed(skull);
    shell.into_iter().map(|t| (SHELL, t)).collect()
}

/// The retention cradle: from inside the shell behind each ear down round
/// the back of the head below the rim, its dial at the back.
fn retention(p: &mut Parts, skull: Vec3, dome: &Dome) {
    // (Degrees from the back, height over the skull's centre, off the
    // skin.)
    let half = [
        (0.0f32, -0.044f32, 0.021f32),
        (30.0, -0.031, 0.021),
        (46.0, -0.019, 0.020),
        (62.0, -0.006, 0.017),
    ];
    let at = |deg: f32, y: f32, off: f32| {
        let (s, c) = deg.to_radians().sin_cos();
        at_head(skull, dome.centre, Vec3::new(s, 0.0, c), y)
            + Vec3::new(s, 0.0, c) * (off - PAD_GAP)
    };
    let up = dome.rim_height((180.0f32 - 84.0).to_radians()) + 0.004;
    let mut path = vec![at(-84.0, up, 0.010)];
    path.extend(half.iter().skip(1).rev().map(|&(d, y, o)| at(-d, y, o)));
    path.extend(half.iter().map(|&(d, y, o)| at(d, y, o)));
    path.push(at(84.0, up, 0.010));
    p.slot(DETAIL)
        .sweep(&path, &vec![0.0042; path.len()], 4, false);
    let back = path[half.len()];
    p.slot(DETAIL).tube(
        back - Vec3::Z * 0.003,
        back + Vec3::Z * 0.009,
        0.0115,
        0.0105,
        6,
        true,
    );
}

/// The straps: in front of and behind each ear down to the splitter
/// under it, on along the jaw's underside to the buckle under the chin.
/// From the splitter on they follow the face's skin as drawn at
/// [`STRAP_OUT`] (v3, the user's decision of 2026-11-28: the jaw's
/// underside slopes into the throat, so the straps are refitted to it;
/// before they were fixed points fitted to the level jaw), over every
/// beard – pressed to at most `faces::UNDER_STRAPS` there – and the buckle
/// lies flat on the skin under the chin. `tops`: where the two upper
/// straps leave the right side's shell (relative to the skull's centre).
fn straps(p: &mut Parts, skull: Vec3, tops: &[Vec3; 2]) {
    let f = crate::faces::Face::get();
    let shift = skull - f.skull();
    let on = |deg: f32, h: f32, out: f32| {
        let (at, n) = skin_at(f, deg.to_radians(), h);
        (at + shift + n * out, n)
    };
    for s in [-1.0f32, 1.0] {
        let v = |x: f32, y: f32, z: f32| skull + Vec3::new(s * x, y, z);
        let split = v(0.0785, -0.056, -0.004);
        for top in tops {
            let top = v(top.x, top.y, top.z);
            p.slot(DETAIL).tube(top, split, 0.0035, 0.0035, 3, false);
        }
        let mut path = vec![split];
        path.extend(
            STRAP_PATH
                .iter()
                .map(|(deg, h)| on(s * deg, *h, STRAP_OUT).0),
        );
        p.slot(DETAIL)
            .sweep(&path, &vec![0.0035; path.len()], 3, false);
    }
    let (centre, half, rot) = buckle(skull);
    p.slot(DETAIL).cuboid(centre, half, rot);
}

/// The face's skin at the grid's column angle `a` (rad), row height `h`
/// and its normal (out of the head): the straps keep their distance along
/// the normal – under the jaw the grid's rays meet the skin at a slant.
fn skin_at(f: &crate::faces::Face, a: f32, h: f32) -> (Vec3, Vec3) {
    let (at, d) = f.surface(a, h);
    let e = 1e-3;
    let da = f.surface(a + e, h).0 - f.surface(a - e, h).0;
    let dh = f.surface(a, h + e).0 - f.surface(a, h - e).0;
    let n = da.cross(dh).normalize_or(d);
    (at, if n.dot(d) < 0.0 { -n } else { n })
}

/// The buckle on a head whose skull is centred at `skull`: its centre,
/// half size and turn. Flat on the skin under the chin – its thin side
/// along the skin's normal – as close as every corner allows (the skin
/// there is curved both ways): each corner at least a pressed beard and a
/// little air out.
pub fn buckle(skull: Vec3) -> (Vec3, Vec3, Quat) {
    let f = crate::faces::Face::get();
    let shift = skull - f.skull();
    let (at, d) = skin_at(f, 0.0, BUCKLE_H);
    let rot = Quat::from_rotation_arc(Vec3::NEG_Z, d);
    let half = Vec3::new(0.018, 0.003, 0.0026);
    let clear = |c: Vec3| {
        [-1.0f32, 1.0].iter().all(|x| {
            [-1.0f32, 1.0].iter().all(|y| {
                [-1.0f32, 1.0].iter().all(|z| {
                    let q = c + rot * (half * Vec3::new(*x, *y, *z));
                    f.over(q) >= crate::faces::UNDER_STRAPS + 0.0007
                })
            })
        })
    };
    let mut out = BUCKLE_OUT;
    while !clear(at + d * out) && out < 0.02 {
        out += 0.0002;
    }
    (at + shift + d * out, half, rot)
}

/// The straps' path from the splitter to the buckle: (the face grid's
/// column angle in degrees, its row height; `faces::Face::surface`) – from
/// under the ear along the jaw's underside to beside the buckle.
pub const STRAP_PATH: [(f32, f32); 4] = [
    (74.0, -0.084),
    (61.0, -0.092),
    (45.0, -0.101),
    (20.0, -0.101),
];
/// The straps' and the buckle's centre over the skin (m): a beard pressed
/// flat under them, the strap's radius and a little air.
pub const STRAP_OUT: f32 = crate::faces::UNDER_STRAPS + 0.0035 + 0.0018;
/// Where the buckle sits (the face grid's row height at its middle) and
/// how far its centre lies over the skin at least (further where the
/// skin's curve asks for it).
pub const BUCKLE_H: f32 = -0.100;
pub const BUCKLE_OUT: f32 = 0.0026 + 0.0022;

/// Adds helmet `h` on a head whose skull is centred at `skull` (rest-pose
/// model coordinates).
pub fn build(p: &mut Parts, h: Helmet, skull: Vec3, detail: Detail) {
    let hi = detail == Detail::High;
    if h.is_hat() {
        let (grid, cell) = hat_surface(h, skull, detail);
        grid.emit(p, skull, cell);
        if h == Helmet::ChristmasHat {
            let (centre, r) = christmas_pompom(skull);
            let (bands, sides) = if hi { (6, 10) } else { (3, 3) };
            p.slot(FUR)
                .ellipsoid(centre, Vec3::splat(r), Quat::IDENTITY, bands, sides);
            if hi {
                christmas_logo(p, skull);
            }
        } else if hi {
            let (centre, half, rot) = fedora_bow(skull);
            p.slot(DETAIL).cuboid(centre, half, rot);
        }
        return;
    }
    if h == Helmet::TimeTrial {
        tt_emit(p, skull, detail);
        if hi {
            straps(p, skull, &TT_STRAPS);
        }
        return;
    }
    let style = road_style(h, skull);
    if hi {
        style.emit(p, skull);
        retention(p, skull, &style.dome);
        // The straps leave the pad in front of and behind the ear.
        let top = |deg: f32| {
            let t = deg.to_radians();
            let y = style.dome.rim_height(t) + 0.003;
            let (at, _) = style.dome.at_height(skull, t, y);
            at - skull - Vec3::new(t.sin(), 0.0, -t.cos()) * 0.003
        };
        straps(p, skull, &[top(57.0), top(118.0)]);
    } else {
        let far = RoadStyle {
            dome: style.dome,
            lanes: &FAR_LANES,
            cols: &FAR_COLS,
            vents: &[],
        };
        // (The grid's four corners are flat slivers on the edge: cut.)
        let mut shell = far.closed(skull);
        for (a, s) in [(-1.0, 0.0), (-1.0, 1.0), (1.0, 0.0), (1.0, 1.0)] {
            cut_corner(&mut shell, far.dome.at(skull, a, s));
        }
        let (verts, tris) = welded(&shell);
        let shaded: Vec<(Vec3, Vec3)> = verts.iter().map(|v| (*v, far.dome.normal(*v))).collect();
        p.slot(SHELL).add_shaded(&shaded, &tris);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Model;
    use crate::pose::nodes::{CAP, HEAD, TORSO};
    use crate::rider;

    /// The triangles of node `name` in rest-pose model coordinates
    /// (`slot`: only that material's).
    fn node_tris(m: &Model, name: &str, slot: Option<&str>) -> Vec<[Vec3; 3]> {
        let i = m.node(name).unwrap_or_else(|| panic!("{name}"));
        let w = m.world(i);
        m.nodes[i]
            .primitives
            .iter()
            .filter(|p| slot.is_none_or(|s| m.materials[p.material].name == s))
            .flat_map(|p| {
                p.indices.chunks(3).map(move |t| {
                    [0, 1, 2].map(|k| w.transform_point3(Vec3::from(p.positions[t[k] as usize])))
                })
            })
            .collect()
    }

    /// Where the segment p0 → p1 crosses triangle `t` (share of the way).
    fn crossing(p0: Vec3, p1: Vec3, t: &[Vec3; 3]) -> Option<f32> {
        let d = p1 - p0;
        let (e1, e2) = (t[1] - t[0], t[2] - t[0]);
        let h = d.cross(e2);
        let a = e1.dot(h);
        if a.abs() < 1e-12 {
            return None;
        }
        let f = 1.0 / a;
        let s = p0 - t[0];
        let u = f * s.dot(h);
        let q = s.cross(e1);
        let v = f * d.dot(q);
        if !(0.0..=1.0).contains(&u) || v < 0.0 || u + v > 1.0 {
            return None;
        }
        Some(f * e2.dot(q))
    }

    fn shell(h: Helmet) -> Vec<[Vec3; 3]> {
        let skull = rider::skull_centre();
        outer(h, skull).into_iter().map(|(_, t)| t).collect()
    }

    /// Up close a helmet stays in its budget, far away it is a few dozen
    /// triangles (the base helmet no more than before v3.40); the whole
    /// rider model stays in the validator's budget.
    #[test]
    fn helmets_stay_in_their_triangle_budgets() {
        let hi = rider::build(Detail::High);
        let lo = rider::build(Detail::Low);
        for h in Helmet::ALL {
            let near = hi.triangles_below(hi.node(h.node()));
            let far = lo.triangles_below(lo.node(h.node()));
            eprintln!("{h:?}: {near} triangles, far {far}");
            assert!((200..=h.max_triangles()).contains(&near), "{h:?}: {near}");
            assert!((8..=MAX_TRIANGLES_FAR).contains(&far), "{h:?}: {far}");
        }
        let base_far = lo.triangles_below(lo.node(HELMET_ROAD));
        assert!(base_far <= 48, "far base helmet: {base_far}");
        // The near rider file (its parts are files of their own, 4N N8).
        let file = crate::rider_split::strip(&hi);
        eprintln!("rider file: {} triangles", file.triangles());
        assert!(file.triangles() <= crate::manifest::MAX_TRIANGLES_RIDER);
    }

    /// The shell is the helmet slot (colour, finish, the designer's
    /// pattern), symmetric about the middle with its middle lane on top
    /// (the pattern's stripe, |x| < 2 cm); vents, rim and straps are the
    /// detail slot; the TT helmet's visor is a lens.
    #[test]
    fn shells_are_symmetric_and_carry_the_pattern() {
        let m = rider::build(Detail::High);
        let skull = rider::skull_centre();
        // (The Christmas hat flops to one side: its own test.)
        for h in Helmet::ALL
            .into_iter()
            .filter(|h| *h != Helmet::ChristmasHat)
        {
            // The fedora's felt is its shell (a fixed red, no pattern).
            let slot = if h == Helmet::RedFedora { FELT } else { SHELL };
            let shell = node_tris(&m, h.node(), Some(slot));
            assert!(!shell.is_empty(), "{h:?}");
            let pts: Vec<Vec3> = shell.iter().flatten().copied().collect();
            for p in &pts {
                let mirror = Vec3::new(-p.x, p.y, p.z);
                assert!(
                    pts.iter().any(|q| q.distance(mirror) < 1e-4),
                    "{h:?}: {p} has no mirror image"
                );
            }
            assert!(
                pts.iter().any(|p| p.x.abs() < 0.02 && p.y > skull.y + 0.1),
                "{h:?}: the stripe's lane"
            );
            assert!(!node_tris(&m, h.node(), Some(DETAIL)).is_empty(), "{h:?}");
            let lens = node_tris(&m, h.node(), Some(LENS));
            assert_eq!(!lens.is_empty(), h == Helmet::TimeTrial, "{h:?}");
        }
    }

    /// The road-style helmets and the time-trial one without their straps
    /// and cradle: shell, rim and openings.
    fn body(h: Helmet, skull: Vec3) -> Parts {
        let mut p = Parts::new();
        if h == Helmet::TimeTrial {
            tt_emit(&mut p, skull, Detail::High);
        } else {
            road_style(h, skull).emit(&mut p, skull);
        }
        p
    }

    const SHELLS: [Helmet; 4] = [
        Helmet::Road,
        Helmet::Light,
        Helmet::AeroRoad,
        Helmet::TimeTrial,
    ];

    /// Every helmet is a closed shell worn on a head (the user's report of
    /// 2026-12-24, "why is that model open?"): shell, openings, lip and
    /// pad are one surface without a gap – its only free edge is the
    /// liner's end, close to the skin inside the shell (and, on the
    /// time-trial helmet, the visor's lower edge in front of the face).
    #[test]
    fn every_helmet_is_one_closed_shell_down_to_the_head() {
        let skull = rider::skull_centre();
        let head = crate::hair::Head::get();
        for h in SHELLS {
            let p = body(h, skull);
            // (The visor's inner side is a layer of its own.)
            let tris: Vec<Tri> = p
                .shapes()
                .flat_map(|(_, s)| s.tris().collect::<Vec<_>>())
                .collect();
            let (verts, ids) = welded(&tris);
            let mut edges: HashMap<(u32, u32), usize> = HashMap::new();
            for t in &ids {
                for k in 0..3 {
                    let (a, b) = (t[k], t[(k + 1) % 3]);
                    *edges.entry((a.min(b), a.max(b))).or_default() += 1;
                }
            }
            let mut free = 0;
            for ((a, b), n) in &edges {
                if *n > 1 {
                    continue;
                }
                free += 1;
                let mid = 0.5 * (verts[*a as usize] + verts[*b as usize]);
                let q = mid - skull;
                let most = if h == Helmet::TimeTrial { 0.017 } else { 0.011 };
                let visor = h == Helmet::TimeTrial && q.z < -0.02 && q.y < 0.062;
                let over = q.length() - head.smooth(q.normalize(), false);
                assert!(
                    visor || over < most,
                    "{h:?}: open at {q}, {over} over the skin"
                );
            }
            assert!(free > 10, "{h:?}: {free}");
        }
    }

    /// The openings are inlets inside the shell: none reaches its edge or
    /// another one, each is a slot narrower than its lane, longer than
    /// wide, with rounded ends, and deep and black inside.
    #[test]
    fn the_openings_are_holes_inside_the_shell() {
        let skull = rider::skull_centre();
        assert_eq!(slots_of(INSIDE), (1.0, 1.0));
        for h in [Helmet::Road, Helmet::Light, Helmet::AeroRoad] {
            let style = road_style(h, skull);
            let edge = style.edge(skull);
            let holes: Vec<(usize, Hole)> = style
                .vents
                .iter()
                .flat_map(|v| [-1.0f32, 1.0].map(|s| (v.lane, style.hole(skull, v, s))))
                .collect();
            for (i, (lane, hole)) in holes.iter().enumerate() {
                let t = &hole.top;
                let wide = t[2].distance(t[7]).max(t[3].distance(t[6]));
                let long = middle(&[t[0], t[1]]).distance(middle(&[t[4], t[5]]));
                assert!(
                    (0.008..0.028).contains(&wide),
                    "{h:?} lane {lane}: {wide} wide"
                );
                assert!(
                    long > 1.2 * wide,
                    "{h:?} lane {lane}: {long} long, {wide} wide"
                );
                assert!(
                    t[0].distance(t[1]) < 0.7 * wide,
                    "{h:?} lane {lane}: square end"
                );
                let deep = middle(&hole.bottom).distance(middle(t));
                assert!(
                    deep > 0.009 && deep > 0.45 * wide.min(0.02),
                    "{h:?} lane {lane}: {deep} deep, {wide} wide"
                );
                let off = |q: &Vec3| edge.iter().map(|e| e.distance(*q)).fold(f32::MAX, f32::min);
                let near = t.iter().map(off).fold(f32::MAX, f32::min);
                assert!(near > 0.012, "{h:?} lane {lane}: {near} off the edge");
                for (_, other) in &holes[..i] {
                    let gap = t
                        .iter()
                        .flat_map(|a| other.top.iter().map(move |b| a.distance(*b)))
                        .fold(f32::MAX, f32::min);
                    assert!(gap > 0.005, "{h:?} lane {lane}: {gap} between two openings");
                }
            }
        }
        let (_, dark, _) = tt_skin(skull, true);
        assert!(!dark.is_empty());
    }

    fn slots_of(name: &str) -> (f32, f32) {
        let s = crate::slots::get(name).unwrap();
        assert!(s.color < 0x0A0A0A, "black");
        (s.metallic, s.roughness)
    }

    /// The fit: the edge level on the head – over the forehead a finger
    /// or two above the brows, close above the ears, not below the
    /// middle of the back of the head –, the shell close round the head
    /// (no slab) and no long tail behind it.
    #[test]
    fn the_road_helmets_sit_level_and_close() {
        let skull = rider::skull_centre();
        let head = crate::hair::Head::get();
        for h in [Helmet::Road, Helmet::Light, Helmet::AeroRoad] {
            let style = road_style(h, skull);
            let rim: Vec<RimPoint> = style
                .edge(skull)
                .iter()
                .map(|e| style.rim(skull, *e))
                .collect();
            for r in &rim {
                let (lip, pad) = (r.lip - skull, r.pad - skull);
                let under = lip.distance(pad);
                assert!(under < 0.052, "{h:?}: {under} under the shell at {lip}");
                assert!(
                    (pad.y - lip.y).abs() < 0.004,
                    "{h:?}: the underside is level"
                );
                assert!((-0.03..0.055).contains(&lip.y), "{h:?}: {lip}");
                if lip.z < -0.08 && lip.x.abs() < 0.03 {
                    assert!(lip.y > 0.042, "{h:?}: over the brows {lip}");
                }
                if lip.z.abs() < 0.02 {
                    let ear = rider::face::EAR[1] + rider::face::EAR_RADII[1];
                    assert!(
                        (0.010..0.028).contains(&(lip.y - ear)),
                        "{h:?}: over the ear {lip}"
                    );
                }
            }
            for t in style.closed(skull).iter().flatten() {
                let q = *t - skull;
                let over = q.length() - head.smooth(q.normalize(), false);
                assert!(
                    (0.010..0.062).contains(&over),
                    "{h:?}: {over} over the head at {q}"
                );
                assert!(q.z < 0.155, "{h:?}: tail {q}");
            }
        }
    }

    /// No clipping: the hair styles, faces, glasses (under the road
    /// helmets' brow), the cotton cap and the head itself never cross a
    /// helmet's shell.
    #[test]
    fn helmets_clear_hair_glasses_caps_and_the_head() {
        let m = rider::build(Detail::High);
        // Every hair style of the 4N catalogue, every moustache and beard,
        // the age's face (spec §14 Phase 4, 4N N5, N6).
        let mut items: Vec<&str> = (0..ocw_core::character::HAIR_STYLES.len() as u8)
            .flat_map(|h| rider::hair_nodes(h).iter().copied())
            .collect();
        items.sort_unstable();
        items.dedup();
        // Every face shape's (4N Q35 (b)).
        for f in rider::all_face_nodes() {
            items.extend(f.moustaches);
            items.extend(f.beards);
            items.extend(f.lines);
            items.extend(f.lids);
            items.extend([f.features, f.lips, f.lip_lower, f.jaw]);
        }
        items.extend([opt::GLASSES_SPORT, opt::GLASSES_ROUND, CAP, HEAD]);
        items.extend(opt::GLASSES_PAIRS);
        let mut clips = Vec::new();
        for h in Helmet::ALL {
            let shell = shell(h);
            for &item in &items {
                // The visor replaces the glasses and the cap
                // (rider::visible).
                if h == Helmet::TimeTrial && (item.starts_with("glasses") || item == CAP) {
                    continue;
                }
                // No cap under the fedora either.
                if h.is_hat() && item == CAP {
                    continue;
                }
                let skull = rider::skull_centre();
                let hits: Vec<Vec3> = node_tris(&m, item, None)
                    .iter()
                    .flat_map(|t| [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])])
                    .filter_map(|(a, b)| {
                        shell.iter().find_map(|s| {
                            crossing(a, b, s)
                                .filter(|k| (1e-4..1.0 - 1e-4).contains(k))
                                .map(|k| a + (b - a) * k - skull)
                        })
                    })
                    .collect();
                if let Some(at) = hits.first() {
                    clips.push(format!("{h:?} x {item}: {} edges, at {at}", hits.len()));
                }
            }
        }
        assert!(clips.is_empty(), "{clips:#?}");
    }

    /// The buckle sits under the chin (bug 2026-11-25; v3 2026-11-28: on
    /// the sloped jaw): for every helmet the buckle is centred, lies on
    /// the skin under the chin – every corner 0.3 – 15 mm out of it – in
    /// front of the throat; and the straps from the splitters to it follow
    /// the skin: every vertex of their lower part 0.5 – 14 mm out of it (along the grid's rays, which meet the skin at a slant under the jaw).
    /// On every face shape (4N Q35 (b): none stands out of the Classic
    /// face the straps are fitted to).
    #[test]
    fn the_buckle_sits_under_the_chin() {
        // (Both ends of the female-to-male slider, 4S F3.)
        for k in 0..crate::faces::SHAPES {
            for female in [false, true] {
                buckle_under_the_chin(k, female);
            }
        }
    }

    fn buckle_under_the_chin(k: usize, female: bool) {
        let m = rider::build(Detail::High);
        let skull = rider::skull_centre();
        let f = crate::faces::Face::of_end(k, female);
        assert!(skull.distance(f.skull()) < 1e-6);
        for h in Helmet::ALL.into_iter().filter(|h| h.has_straps()) {
            let pts: Vec<Vec3> = node_tris(&m, h.node(), Some(DETAIL))
                .into_iter()
                .flatten()
                .collect();
            // The buckle: the points of the cuboid round its centre.
            let (centre, _, _) = buckle(skull);
            let buckle: Vec<Vec3> = pts
                .iter()
                .copied()
                .filter(|p| p.distance(centre) < 0.0225)
                .filter(|p| p.x.abs() < 0.0181 + 1e-4)
                .collect();
            assert!(buckle.len() >= 8, "{h:?}");
            let mid = buckle.iter().sum::<Vec3>() / buckle.len() as f32;
            assert!(mid.x.abs() < 1e-3, "{h:?}: {mid}");
            for p in &buckle {
                let over = f.over(*p);
                assert!(
                    (0.0003..0.015).contains(&over),
                    "{h:?} on face {k}: buckle {over} at {}",
                    *p - skull
                );
            }
            // Under the chin, in front of the throat.
            let q = mid - skull;
            assert!(q.y < -0.09 && q.z < -0.05, "{h:?}: {q}");
            // The straps' lower part (below the splitters, in front of
            // the ears) on the skin.
            for p in pts
                .iter()
                .filter(|p| p.y - skull.y < -0.07 && p.z - skull.z < -0.01)
                .filter(|p| !buckle.contains(p))
            {
                let over = f.over(*p);
                assert!(
                    (0.0005..0.014).contains(&over),
                    "{h:?} on face {k}: strap {over} at {}",
                    *p - skull
                );
            }
        }
    }

    /// The straps run over the facial hair (spec §14 Phase 4, 4N N6): no
    /// moustache or beard comes out through a strap, the retention band
    /// or the buckle of any helmet.
    #[test]
    fn the_straps_run_over_every_beard() {
        let built = rider::build(Detail::High);
        let mut clips = Vec::new();
        // At both ends of the female-to-male slider and in the middle
        // (4S F3: the face files' morph target baked).
        for w in [0.0, 0.5, 1.0] {
            let m = built.morphed(&[w]);
            for h in Helmet::ALL.into_iter().filter(|h| h.has_straps()) {
                let straps = node_tris(&m, h.node(), Some(DETAIL));
                assert!(!straps.is_empty(), "{h:?}");
                // Every face shape's (4N Q35 (b)): the facial hair, the face
                // (with the jaw since the bug of 2026-11-25), the lips, the
                // older riders' softer jaw; and the head itself.
                let items: Vec<&str> = rider::all_face_nodes()
                    .flat_map(|f| {
                        f.moustaches.into_iter().chain(f.beards).chain([
                            f.features,
                            f.lips,
                            f.lip_lower,
                            f.jaw,
                        ])
                    })
                    .chain([HEAD])
                    .collect();
                for item in &items {
                    let skull = rider::skull_centre();
                    let hits: Vec<Vec3> = node_tris(&m, item, None)
                        .iter()
                        .flat_map(|t| [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])])
                        .filter_map(|(a, b)| {
                            straps.iter().find_map(|s| {
                                crossing(a, b, s)
                                    .filter(|k| (1e-4..1.0 - 1e-4).contains(k))
                                    .map(|k| a + (b - a) * k - skull)
                            })
                        })
                        .collect();
                    if let Some(at) = hits.first() {
                        clips.push(format!(
                            "{h:?} x {item} (slider {w}): {} edges, at {at}",
                            hits.len()
                        ));
                    }
                }
            }
        }
        assert!(clips.is_empty(), "{clips:#?}");
    }

    /// The glasses sit on the face (2026-11-17, the face of 4N): no edge
    /// of the eyes, brows, ears, lips or chin goes through a lens, frame
    /// or temple, nor one of the glasses through them – on every face
    /// shape (4N Q35 (b)), with the blink lids (Q33 (b)) open and closed.
    #[test]
    fn the_glasses_clear_the_face() {
        let built = rider::build(Detail::High);
        // At both ends of the female-to-male slider and in the middle
        // (4S F3).
        for w in [0.0, 0.5, 1.0] {
            let mut m = built.morphed(&[w]);
            for k in 0..crate::faces::SHAPES as u8 {
                let f = rider::face_nodes(k);
                for closed in [0.0, 0.5, 1.0] {
                    for lid in f.lids {
                        let i = m.node(lid).unwrap();
                        m.nodes[i].rotation = rider::blink_lid_rotation(closed);
                    }
                    glasses_clear(&m, f);
                }
            }
        }
    }

    fn glasses_clear(m: &Model, f: &rider::FaceNodes) {
        let mut face = node_tris(m, f.features, None);
        assert!(!face.is_empty());
        // The lips (Q24) in their own nodes, the blink lids (Q33).
        face.extend(node_tris(m, f.lips, None));
        face.extend(node_tris(m, f.lip_lower, None));
        face.extend(node_tris(m, f.lids[0], None));
        face.extend(node_tris(m, f.lids[1], None));
        let edges = |t: &[[Vec3; 3]]| -> Vec<(Vec3, Vec3)> {
            t.iter()
                .flat_map(|t| [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])])
                .collect()
        };
        let mut clips = Vec::new();
        for g in [opt::GLASSES_SPORT, opt::GLASSES_ROUND]
            .into_iter()
            .chain(opt::GLASSES_PAIRS)
        {
            let glasses = node_tris(m, g, None);
            let hits = edges(&face)
                .iter()
                .filter(|(a, b)| {
                    glasses.iter().any(|s| {
                        crossing(*a, *b, s).is_some_and(|k| (1e-4..1.0 - 1e-4).contains(&k))
                    })
                })
                .count()
                + edges(&glasses)
                    .iter()
                    .filter(|(a, b)| {
                        face.iter().any(|s| {
                            crossing(*a, *b, s).is_some_and(|k| (1e-4..1.0 - 1e-4).contains(&k))
                        })
                    })
                    .count();
            if hits > 0 {
                clips.push(format!("{g} x {}: {hits} edges", f.features));
            }
        }
        assert!(clips.is_empty(), "{clips:#?}");
    }

    /// The TT helmet's visor sits in front of the eyes, where glasses
    /// would be: seen from the skull's centre both glasses' lenses are
    /// behind it.
    #[test]
    fn the_visor_covers_the_glasses() {
        let m = rider::build(Detail::High);
        let skull = rider::skull_centre();
        let visor: Vec<[Vec3; 3]> = outer(Helmet::TimeTrial, skull)
            .into_iter()
            .filter(|(slot, _)| *slot == LENS)
            .map(|(_, t)| t)
            .collect();
        assert!(!visor.is_empty());
        for glasses in [opt::GLASSES_SPORT, opt::GLASSES_ROUND] {
            for t in node_tris(&m, glasses, Some(LENS)) {
                // The lenses' front (the rest lies in the face).
                for p in t.into_iter().filter(|p| p.z < skull.z - 0.075) {
                    let far = skull + (p - skull) * 4.0;
                    let hit = visor
                        .iter()
                        .filter_map(|s| crossing(skull, far, s))
                        .any(|k| k > 0.25);
                    assert!(hit, "{glasses}: {} not behind the visor", p - skull);
                }
            }
        }
    }

    /// One helmet per look, whatever the kit: the base helmet or the worn
    /// variant.
    #[test]
    fn a_look_wears_exactly_one_helmet() {
        let c = ocw_core::Character::default();
        let optional = rider::optional();
        for h in Helmet::ALL {
            assert!(optional.contains(&h.node()), "{h:?}");
        }
        for kit in [
            vec![],
            vec!["helmet-light"],
            vec!["helmet-aero-road", "cap-cotton"],
            vec!["helmet-tt", "shoes-race"],
            vec!["helmet-red-fedora", "cap-cotton"],
            vec!["helmet-christmas-hat", "cap-cotton"],
        ] {
            let shown = rider::visible(&c, &kit);
            let worn: Vec<Helmet> = Helmet::ALL
                .into_iter()
                .filter(|h| shown.contains(&h.node()))
                .collect();
            assert_eq!(worn.len(), 1, "{kit:?}: {worn:?}");
        }
    }

    /// The point of triangle `t` closest to `p` (Ericson, Real-Time
    /// Collision Detection 5.1.5).
    fn closest_on_triangle(p: Vec3, t: &[Vec3; 3]) -> Vec3 {
        let [a, b, c] = *t;
        let (ab, ac, ap) = (b - a, c - a, p - a);
        let (d1, d2) = (ab.dot(ap), ac.dot(ap));
        if d1 <= 0.0 && d2 <= 0.0 {
            return a;
        }
        let bp = p - b;
        let (d3, d4) = (ab.dot(bp), ac.dot(bp));
        if d3 >= 0.0 && d4 <= d3 {
            return b;
        }
        let vc = d1 * d4 - d3 * d2;
        if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
            return a + ab * (d1 / (d1 - d3));
        }
        let cp = p - c;
        let (d5, d6) = (ab.dot(cp), ac.dot(cp));
        if d6 >= 0.0 && d5 <= d6 {
            return c;
        }
        let vb = d5 * d2 - d1 * d6;
        if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
            return a + ac * (d2 / (d2 - d6));
        }
        let va = d3 * d6 - d5 * d4;
        if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
            return b + (c - b) * ((d4 - d3) / ((d4 - d3) + (d5 - d6)));
        }
        let denom = 1.0 / (va + vb + vc);
        a + ab * (vb * denom) + ac * (vc * denom)
    }

    /// On the bike in the riding pose every helmet stays clear of the
    /// back, and the TT helmet's tail runs along it in the TT position:
    /// its tip a few centimetres over the jersey.
    #[test]
    fn helmets_clear_the_back_and_the_tt_tail_follows_it() {
        use crate::pose::{self, Fit, PoseParams, RiderRig};
        use ocw_core::ProfileId;
        let rest = rider::build(Detail::High);
        let rig = RiderRig::from_model(&rest).unwrap();
        for (h, profile) in [
            (Helmet::Road, ProfileId::Road),
            (Helmet::Light, ProfileId::RoadClimbing),
            (Helmet::AeroRoad, ProfileId::RoadAero),
            (Helmet::Road, ProfileId::TimeTrial),
            (Helmet::TimeTrial, ProfileId::TimeTrial),
            (Helmet::RedFedora, ProfileId::RoadAero),
            (Helmet::RedFedora, ProfileId::TimeTrial),
            (Helmet::ChristmasHat, ProfileId::RoadAero),
            (Helmet::ChristmasHat, ProfileId::TimeTrial),
        ] {
            let bike = crate::bikes::rig(profile);
            let mut m = rest.clone();
            pose::pose(&rig, &bike, &Fit::new(&rig, &bike), &PoseParams::default()).apply(&mut m);
            let (torso, helmet) = (m.node(TORSO).unwrap(), m.node(h.node()).unwrap());
            let back: Vec<[Vec3; 3]> = m.nodes[torso]
                .primitives
                .iter()
                .flat_map(|p| {
                    p.indices
                        .chunks(3)
                        .map(|t| [0, 1, 2].map(|k| Vec3::from(p.positions[t[k] as usize])))
                })
                .collect();
            let to_torso = m.world(torso).inverse() * m.world(helmet);
            // Signed distance to the torso's surface (< 0: inside).
            let gap = |q: Vec3| {
                back.iter()
                    .map(|t| {
                        let c = closest_on_triangle(q, t);
                        let n = (t[1] - t[0]).cross(t[2] - t[0]);
                        let d = q.distance(c);
                        if (q - c).dot(n) < 0.0 { -d } else { d }
                    })
                    .min_by(|a, b| a.abs().total_cmp(&b.abs()))
                    .unwrap()
            };
            let rest_w = rest.world(rest.node(h.node()).unwrap());
            let mut tip = (f32::MIN, Vec3::ZERO);
            let mut closest = (f32::MAX, Vec3::ZERO);
            for prim in &m.nodes[helmet].primitives {
                for v in &prim.positions {
                    let v = Vec3::from(*v);
                    let g = gap(to_torso.transform_point3(v));
                    if g < closest.0 {
                        closest = (g, rest_w.transform_point3(v) - rider::skull_centre());
                    }
                    let z = rest_w.transform_point3(v).z;
                    if z > tip.0 {
                        tip = (z, v);
                    }
                }
            }
            let tip_gap = gap(to_torso.transform_point3(tip.1));
            eprintln!(
                "{h:?} on the {profile:?} bike: rear edge {tip_gap:.3} m over the back, \
                 closest {:.3} m at {}",
                closest.0, closest.1
            );
            assert!(
                closest.0 > 0.0,
                "{h:?} on the {profile:?} bike: in the torso"
            );
            if h == Helmet::TimeTrial {
                assert!((0.015..0.09).contains(&tip_gap), "TT tail {tip_gap}");
            }
        }
    }
    /// The red fedora (spec 4C *Free kit items*) sits on the head: its
    /// band above the brows and the ears, the sweatband round the head and
    /// clear of it, the brim's underside above the eyes; a red felt crown
    /// with a centre crease (the middle of the top lower than its sides)
    /// and a black band; no cap under it, the glasses stay; no straps.
    #[test]
    fn the_red_fedora_sits_on_the_head() {
        let m = rider::build(Detail::High);
        let skull = rider::skull_centre();
        let felt = node_tris(&m, Helmet::RedFedora.node(), Some(FELT));
        let band = node_tris(&m, Helmet::RedFedora.node(), Some(DETAIL));
        assert!(!felt.is_empty() && !band.is_empty());
        assert!(node_tris(&m, Helmet::RedFedora.node(), Some(SHELL)).is_empty());
        let rel: Vec<Vec3> = felt.iter().flatten().map(|p| *p - skull).collect();
        // Lowest point: the brim's front, above the eyes (the glasses sit
        // at about −3 cm).
        let low = rel.iter().map(|p| p.y).fold(f32::MAX, f32::min);
        assert!((0.015..0.03).contains(&low), "brim's lowest point {low}");
        // The top: the crease in the middle lower than the crown's sides.
        let top = rel.iter().map(|p| p.y).fold(f32::MIN, f32::max);
        let mid = rel
            .iter()
            .filter(|p| p.x.abs() < 1e-4 && (p.z - fedora::BAND_Z).abs() < 1e-4)
            .map(|p| p.y)
            .fold(f32::MIN, f32::max);
        assert!(top > rider::SKULL_RADII[1] + 0.03, "crown {top}");
        assert!(mid < top - 0.01, "crease {mid} under {top}");
        // The brim reaches out 5 cm beyond the band, turned up at the back.
        let back = rel.iter().map(|p| p.z).fold(f32::MIN, f32::max);
        assert!(
            back > fedora::BAND_Z + fedora::BAND_HALF.1 + 0.045,
            "{back}"
        );
        let back_edge = rel
            .iter()
            .filter(|p| p.z > back - 0.003 && p.x.abs() < 0.01)
            .map(|p| p.y)
            .fold(f32::MIN, f32::max);
        assert!(back_edge > fedora::BAND_Y + 0.01, "turned up {back_edge}");
        // The head's skin (the skull's ellipsoid) is inside the sweatband
        // at its height all round.
        let (sin, sh) = fedora::SWEATBAND;
        for k in 0..48 {
            let t = std::f32::consts::TAU * k as f32 / 48.0;
            let y = fedora_band_y(t) + 0.5 * sh;
            let band = fedora_at(t, 1.0, -sin, y);
            let r = rider::SKULL_RADII;
            let q = (band.x / r[0]).powi(2) + (y / r[1]).powi(2) + (band.z / r[2]).powi(2);
            assert!(q > 1.15, "sweatband at {t}: {q}");
        }
        // The band's lower edge above the ears (their top at about
        // +0.5 cm).
        assert!(fedora_band_y(std::f32::consts::FRAC_PI_2) > 0.02);
        // No cap under it, the glasses stay, one helmet.
        let c = ocw_core::Character {
            glasses: 1,
            ..Default::default()
        };
        let shown = rider::visible(&c, &["helmet-red-fedora", "cap-cotton"]);
        assert!(shown.contains(&opt::HELMET_RED_FEDORA));
        assert!(!shown.contains(&CAP) && !shown.contains(&HELMET_ROAD));
        assert!(shown.contains(&opt::GLASSES_SPORT));
        assert!(!Helmet::RedFedora.has_straps());
    }
    /// The Christmas hat (spec 4C *Free kit items*): a red cone over a
    /// white fur band, flopping over to the right with the pompom at its
    /// tip beside the head; the "newk it" logo on the band's front –
    /// centred, upright, its letters magenta over the dark gap, as wide
    /// and high as the artwork's proportions say (not stretched round the
    /// band); the fur band round the head above the brows and the ears;
    /// no cap under it, the glasses stay; the far model in its budget.
    #[test]
    fn the_christmas_hat_sits_on_the_head_with_the_logo() {
        let m = rider::build(Detail::High);
        let skull = rider::skull_centre();
        let node = Helmet::ChristmasHat.node();
        let felt = node_tris(&m, node, Some(FELT));
        let fur = node_tris(&m, node, Some(FUR));
        assert!(!felt.is_empty() && !fur.is_empty());
        // The cone over the head, the tip and pompom down on the right.
        let (pom, r) = christmas_pompom(skull);
        let pom = pom - skull;
        assert!(pom.x > 0.1 && pom.y > 0.06 && pom.y < 0.2, "pompom {pom}");
        let top = felt
            .iter()
            .flatten()
            .map(|p| p.y - skull.y)
            .fold(f32::MIN, f32::max);
        assert!(top > rider::SKULL_RADII[1] + 0.06, "cone {top}");
        assert!(r > 0.015);
        // The fur band's lining clear of the skull all round.
        for k in 0..48 {
            let t = TAU * k as f32 / 48.0;
            let (q, _) = christmas_at(t, -0.003, christmas_band_y(t) + 0.006);
            let rr = rider::SKULL_RADII;
            let e = (q.x / rr[0]).powi(2) + (q.y / rr[1]).powi(2) + (q.z / rr[2]).powi(2);
            assert!(e > 1.15, "lining at {t}: {e}");
        }
        assert!(christmas_band_y(FRAC_PI_2) > 0.02, "above the ears");
        // The logo: magenta letters over the dark gap, on the front.
        let pink = node_tris(&m, node, Some(crate::livery::PINK));
        let ink = node_tris(&m, node, Some(crate::livery::INK));
        assert!(!pink.is_empty() && !ink.is_empty());
        let logo: Vec<Vec3> = pink
            .iter()
            .chain(&ink)
            .flatten()
            .map(|p| *p - skull)
            .collect();
        let lo = logo.iter().fold(Vec3::MAX, |a, b| a.min(*b));
        let hi = logo.iter().fold(Vec3::MIN, |a, b| a.max(*b));
        assert!((lo.x + hi.x).abs() < 0.004, "centred: {lo} {hi}");
        assert!(hi.z < christmas::BAND_Z - 0.06, "on the front: {hi}");
        let (y0, y1) = (
            christmas_band_y(0.0),
            christmas_band_y(0.0) + christmas::FUR_H,
        );
        assert!(lo.y > y0 && hi.y < y1, "on the band: {lo} {hi}");
        // Its arc length across = the artwork's width (not stretched).
        let mut arc = 0.0;
        let mut prev = christmas_band_point(-0.5 * christmas::LOGO_WIDTH, 0.0).0;
        for k in 1..=100 {
            let u = -0.5 * christmas::LOGO_WIDTH + christmas::LOGO_WIDTH * k as f32 / 100.0;
            let q = christmas_band_point(u, 0.0).0;
            arc += q.distance(prev);
            prev = q;
        }
        assert!((arc - christmas::LOGO_WIDTH).abs() < 0.001, "arc {arc}");
        // Read from the front: the decal's +u runs to the rider's left.
        assert!(christmas_band_point(0.02, 0.0).0.x < christmas_band_point(-0.02, 0.0).0.x);
        let height = hi.y - lo.y;
        assert!((0.015..0.03).contains(&height), "logo height {height}");
        let logo_tris = node_tris(&m, node, Some(crate::livery::PINK)).len()
            + node_tris(&m, node, Some(crate::livery::INK)).len();
        assert!(logo_tris <= christmas::LOGO_TRIANGLES, "{logo_tris}");
        // No cap under it, the glasses stay, one helmet.
        let c = ocw_core::Character {
            glasses: 2,
            ..Default::default()
        };
        let shown = rider::visible(&c, &["helmet-christmas-hat", "cap-cotton"]);
        assert!(shown.contains(&opt::HELMET_CHRISTMAS_HAT));
        assert!(!shown.contains(&CAP) && !shown.contains(&HELMET_ROAD));
        assert!(shown.contains(&opt::GLASSES_ROUND));
        assert!(!Helmet::ChristmasHat.has_straps());
    }
}
