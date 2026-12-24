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

/// How deep the vents are cut into the shell (m).
pub const VENT_DEPTH: f32 = 0.009;
/// The foam rim along the shell's open edge (m).
pub const RIM: f32 = 0.014;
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

/// What a cell of a helmet's grid is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cell {
    /// No surface (the face opening of the TT helmet).
    Skip,
    /// Surface in a paint slot.
    Paint(&'static str),
    /// A vent: [`VENT_DEPTH`] under the surface, walls to its neighbours.
    Vent,
}

/// A helmet's surface: `pts[row][col]`; cell (r, c) spans rows r, r + 1 and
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

    /// The neighbour of cell (r, c) across its edges (bottom, top, left,
    /// right), `None` off the grid.
    fn neighbours(&self, r: usize, c: usize) -> [(Ix, Ix, Option<Ix>); 4] {
        let (nr, nc) = self.cells();
        let [a, b, d, e] = self.corners(r, c);
        let left = if c > 0 {
            Some((r, c - 1))
        } else if self.wrap {
            Some((r, nc - 1))
        } else {
            None
        };
        let right = if c + 1 < nc {
            Some((r, c + 1))
        } else if self.wrap {
            Some((r, 0))
        } else {
            None
        };
        [
            (a, b, r.checked_sub(1).map(|r| (r, c))),
            (d, e, (r + 1 < nr).then_some((r + 1, c))),
            (a, d, left),
            (b, e, right),
        ]
    }

    /// The painted grid: cell kinds, whether the winding flips (outward
    /// faces seen from `inside`) and the vertex normals.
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
        for (r, c, _) in all().filter(|&(_, _, k)| k != Cell::Skip) {
            for t in tris(r, c) {
                let centroid = t.iter().map(|&i| self.at(i)).sum::<Vec3>() / 3.0;
                sum += normal(t).dot(centroid - inside);
            }
        }
        let flip = sum < 0.0;
        let mut normals = vec![vec![Vec3::ZERO; self.cols()]; self.pts.len()];
        let mut oriented = Vec::new();
        for (r, c, kind) in all() {
            let mut two = tris(r, c);
            if flip {
                for t in &mut two {
                    t.swap(1, 2);
                }
            }
            if kind != Cell::Skip {
                for t in two {
                    let n = normal(t);
                    for (i, j) in t {
                        normals[i][j] += n;
                    }
                }
            }
            oriented.push(two);
        }
        for row in &mut normals {
            for n in row {
                *n = n.normalize_or(Vec3::Y);
            }
        }
        Layout {
            kinds,
            oriented,
            normals,
            cols: nc,
        }
    }

    /// The outer surface's triangles (every cell but the skipped ones, at
    /// the surface), outward wound: for tests (clipping).
    pub fn triangles(
        &self,
        inside: Vec3,
        cell: impl Fn(usize, usize, Vec3) -> Cell,
    ) -> Vec<[Vec3; 3]> {
        let l = self.layout(inside, &cell);
        let mut out = Vec::new();
        for (k, two) in l.oriented.iter().enumerate() {
            if l.kinds[k / l.cols][k % l.cols] == Cell::Skip {
                continue;
            }
            for t in two {
                let t = t.map(|i| self.at(i));
                if (t[1] - t[0]).cross(t[2] - t[0]).length_squared() > 1e-14 {
                    out.push(t);
                }
            }
        }
        out
    }

    /// Adds the surface to `p`: painted cells smooth per slot, vents
    /// recessed with walls, a [`RIM`] (`rim` thick, 0: none) along the
    /// open edges of painted cells (not the visor's).
    pub fn emit(
        &self,
        p: &mut Parts,
        inside: Vec3,
        rim: f32,
        cell: impl Fn(usize, usize, Vec3) -> Cell,
    ) {
        let l = self.layout(inside, &cell);
        let kind = |i: Option<Ix>| i.map_or(Cell::Skip, |(r, c)| l.kinds[r][c]);
        let inner = |i: Ix, d: f32| self.at(i) - l.normals[i.0][i.1] * d;
        let area = |t: &[Vec3; 3]| (t[1] - t[0]).cross(t[2] - t[0]).length_squared() > 1e-14;
        let mut smooth: BTreeMap<&'static str, SmoothShape> = BTreeMap::new();
        let mut flat: Vec<[Vec3; 3]> = Vec::new();
        // A quad facing towards `towards` (two flat triangles).
        let quad = |q: [Vec3; 4], towards: Vec3, flat: &mut Vec<[Vec3; 3]>| {
            let mid = q.iter().sum::<Vec3>() / 4.0;
            let n = (q[1] - q[0]).cross(q[2] - q[0]) + (q[2] - q[0]).cross(q[3] - q[0]);
            let tris = if n.dot(towards - mid) >= 0.0 {
                [[q[0], q[1], q[2]], [q[0], q[2], q[3]]]
            } else {
                [[q[0], q[2], q[1]], [q[0], q[3], q[2]]]
            };
            flat.extend(tris.into_iter().filter(area));
        };
        for (k, &two) in l.oriented.iter().enumerate() {
            let (r, c) = (k / l.cols, k % l.cols);
            match l.kinds[r][c] {
                Cell::Skip => {}
                Cell::Paint(slot) => {
                    let (verts, tris, map) = smooth.entry(slot).or_default();
                    for t in two {
                        if !area(&t.map(|i| self.at(i))) {
                            continue;
                        }
                        tris.push(t.map(|i| {
                            *map.entry(i).or_insert_with(|| {
                                verts.push(self.at(i));
                                verts.len() as u32 - 1
                            })
                        }));
                    }
                    if rim > 0.0 && slot != LENS {
                        let centre = self.centre(r, c);
                        for (a, b, nb) in self.neighbours(r, c) {
                            if kind(nb) != Cell::Skip || self.at(a).distance(self.at(b)) < 0.003 {
                                continue;
                            }
                            let mid = 0.5 * (self.at(a) + self.at(b));
                            quad(
                                [self.at(a), self.at(b), inner(b, rim), inner(a, rim)],
                                mid + (mid - centre),
                                &mut flat,
                            );
                        }
                    }
                }
                Cell::Vent => {
                    let floor = two.map(|t| t.map(|i| inner(i, VENT_DEPTH)));
                    flat.extend(floor.into_iter().filter(area));
                    let centre = self
                        .corners(r, c)
                        .iter()
                        .map(|&i| inner(i, VENT_DEPTH))
                        .sum::<Vec3>()
                        / 4.0;
                    for (a, b, nb) in self.neighbours(r, c) {
                        if kind(nb) == Cell::Vent || self.at(a).distance(self.at(b)) < 1e-6 {
                            continue;
                        }
                        quad(
                            [
                                self.at(a),
                                self.at(b),
                                inner(b, VENT_DEPTH),
                                inner(a, VENT_DEPTH),
                            ],
                            centre,
                            &mut flat,
                        );
                    }
                }
            }
        }
        for (slot, (verts, tris, _)) in smooth {
            p.slot(slot).add_smooth(&verts, &tris);
        }
        if !flat.is_empty() {
            let verts: Vec<Vec3> = flat.iter().flatten().copied().collect();
            let tris: Vec<[u32; 3]> = (0..flat.len() as u32)
                .map(|k| [3 * k, 3 * k + 1, 3 * k + 2])
                .collect();
            p.slot(DETAIL).add_flat(&verts, &tris);
        }
    }
}

struct Layout {
    kinds: Vec<Vec<Cell>>,
    oriented: Vec<[[Ix; 3]; 2]>,
    normals: Vec<Vec<Vec3>>,
    cols: usize,
}

/// (y, z) of the direction `b` in the head's middle plane: 0 to the front
/// (−z), π/2 up, π to the back.
fn dir(b: f32) -> Vec2 {
    Vec2::new(b.sin(), -b.cos())
}

fn cross2(a: Vec2, b: Vec2) -> f32 {
    a.x * b.y - a.y * b.x
}

/// A road-style helmet's shell: an egg over the head, its outline in the
/// middle plane an ellipse (radii `up`, `front`, `back`; tucked in under
/// the back of the head) drawn out to a rear edge (`tail`: the outline is
/// the hull of the ellipse and that point – the sharp rear profile), its
/// width tapering to the back (a teardrop from above). The lanes run from
/// side to side at latitudes φ about the x axis through `centre`, each from
/// the brow (`brow` at the middle, `temples` lower at the sides) to the
/// nape (`nape`, `ears` higher at the sides).
#[derive(Debug, Clone, Copy)]
pub struct Dome {
    pub centre: Vec3,
    pub width: f32,
    pub taper: f32,
    pub up: f32,
    pub front: f32,
    pub back: f32,
    /// Share of `back` lost per radian below the horizontal at the back.
    pub tuck: f32,
    /// The rear edge: direction (b) and distance from the centre.
    pub tail: Option<(f32, f32)>,
    pub brow: f32,
    pub temples: f32,
    pub nape: f32,
    pub ears: f32,
}

impl Dome {
    /// The ellipse's distance from the centre in the direction `b`.
    fn base(&self, b: f32) -> f32 {
        let (s, c) = b.sin_cos();
        let rz = if c >= 0.0 {
            self.front
        } else {
            self.back * (1.0 - self.tuck * (b - PI).max(0.0))
        };
        1.0 / ((s / self.up).powi(2) + (c / rz).powi(2)).sqrt()
    }

    /// The rear edge point and the two points where the outline leaves
    /// the ellipse for it (the tangents from the edge point).
    fn hull(&self) -> Option<(Vec2, Vec2, Vec2)> {
        let (tb, tl) = self.tail?;
        let t = dir(tb) * tl;
        let axis = -t.normalize();
        let (mut hi, mut lo) = ((f32::MIN, t), (f32::MAX, t));
        for i in 0..=720 {
            let b = -1.0 + (PI + 2.2) * i as f32 / 720.0;
            let q = dir(b) * self.base(b);
            let d = q - t;
            let a = cross2(axis, d).atan2_st(axis.dot(d));
            if a > hi.0 {
                hi = (a, q);
            }
            if a < lo.0 {
                lo = (a, q);
            }
        }
        Some((t, hi.1, lo.1))
    }

    /// The outline's distance from the centre in the direction `b`.
    fn radius(&self, b: f32, hull: Option<(Vec2, Vec2, Vec2)>) -> f32 {
        let mut r = self.base(b);
        if let Some((t, a1, a2)) = hull {
            let d = dir(b);
            for a in [a1, a2] {
                let e = a - t;
                let den = cross2(d, e);
                if den.abs() < 1e-9 {
                    continue;
                }
                let s = cross2(t, e) / den;
                let u = cross2(t, d) / den;
                if s > 0.0 && (0.0..=1.0).contains(&u) {
                    r = r.max(s);
                }
            }
        }
        r
    }

    fn width_at(&self, b: f32) -> f32 {
        self.width * (1.0 - self.taper * smoothstep(FRAC_PI_2, PI + 0.3, b))
    }

    /// The shell's points: `lanes` the latitudes between the lanes from
    /// the middle (0) out to the side (π/2, where the lanes meet), mirrored
    /// to the left; `cols` cells from the brow to the nape.
    pub fn grid(&self, lanes: &[f32], cols: usize) -> Grid {
        let hull = self.hull();
        let phis: Vec<f32> = lanes[1..]
            .iter()
            .rev()
            .map(|p| -p)
            .chain(lanes.iter().copied())
            .collect();
        let pts = phis
            .iter()
            .map(|&phi| {
                let side = smoothstep(0.75, FRAC_PI_2, phi.abs());
                let lo = self.brow - self.temples * side;
                let hi = self.nape - self.ears * side;
                (0..=cols)
                    .map(|m| {
                        let b = lo + (hi - lo) * m as f32 / cols as f32;
                        let d = dir(b) * self.radius(b, hull);
                        let (s, c) = phi.sin_cos();
                        self.centre + Vec3::new(self.width_at(b) * s, c * d.x, c * d.y)
                    })
                    .collect()
            })
            .collect();
        Grid { pts, wrap: false }
    }
}

/// A road-style helmet: its shell, lanes and vents.
struct RoadStyle {
    dome: Dome,
    /// Latitudes between the lanes (half, from the middle).
    lanes: &'static [f32],
    cols: usize,
    /// Vents: (lane, from, to), lane 0 the middle one, from / to the share
    /// of the way from the brow (0) to the nape (1).
    vents: &'static [(usize, f32, f32)],
}

impl RoadStyle {
    /// The cell (r, c): the outer lane and the nape row dark, the vents,
    /// the rest the shell.
    fn cell(&self, r: usize, c: usize) -> Cell {
        let half = self.lanes.len() - 1;
        let lane = if r >= half { r - half } else { half - 1 - r };
        let s = (c as f32 + 0.5) / self.cols as f32;
        if lane == half - 1 || c == self.cols - 1 {
            Cell::Paint(DETAIL)
        } else if self
            .vents
            .iter()
            .any(|&(l, from, to)| l == lane && (from..=to).contains(&s))
        {
            Cell::Vent
        } else {
            Cell::Paint(SHELL)
        }
    }
}

fn road_style(h: Helmet, skull: Vec3) -> RoadStyle {
    let centre = skull + Vec3::new(0.0, -0.005, 0.012);
    match h {
        Helmet::Light => RoadStyle {
            dome: Dome {
                centre,
                width: 0.104,
                taper: 0.1,
                up: 0.13,
                front: 0.13,
                back: 0.146,
                tuck: 0.35,
                tail: Some((PI - 0.18, 0.17)),
                brow: 0.5,
                temples: 0.78,
                nape: PI + 0.22,
                ears: 0.3,
            },
            lanes: &[
                0.0, 0.2, 0.38, 0.52, 0.72, 0.86, 1.06, 1.22, 1.38, FRAC_PI_2,
            ],
            cols: 12,
            vents: &[
                (1, 0.06, 0.3),
                (1, 0.36, 0.56),
                (1, 0.62, 0.86),
                (3, 0.06, 0.3),
                (3, 0.36, 0.56),
                (3, 0.62, 0.86),
                (5, 0.1, 0.3),
                (5, 0.4, 0.56),
                (5, 0.62, 0.8),
            ],
        },
        Helmet::AeroRoad => RoadStyle {
            dome: Dome {
                centre,
                width: 0.102,
                taper: 0.2,
                up: 0.13,
                front: 0.13,
                back: 0.142,
                tuck: 0.3,
                tail: Some((PI + 0.02, 0.185)),
                brow: 0.46,
                temples: 0.75,
                nape: PI + 0.25,
                ears: 0.3,
            },
            lanes: &[0.0, 0.2, 0.42, 0.6, 0.85, 1.15, 1.36, FRAC_PI_2],
            cols: 12,
            vents: &[(1, 0.03, 0.2), (3, 0.06, 0.2), (1, 0.8, 0.9)],
        },
        _ => RoadStyle {
            dome: Dome {
                centre,
                width: 0.104,
                taper: 0.12,
                up: 0.13,
                front: 0.13,
                back: 0.138,
                tuck: 0.35,
                tail: Some((PI - 0.12, 0.165)),
                brow: 0.48,
                temples: 0.75,
                nape: PI + 0.25,
                ears: 0.3,
            },
            lanes: &[0.0, 0.2, 0.42, 0.58, 0.82, 0.98, 1.2, 1.36, FRAC_PI_2],
            cols: 12,
            vents: &[
                (1, 0.1, 0.5),
                (1, 0.58, 0.82),
                (3, 0.14, 0.48),
                (3, 0.6, 0.8),
                (5, 0.2, 0.42),
            ],
        },
    }
}

/// The far LOD's lanes and columns of a road-style shell.
const FAR_LANES: [f32; 3] = [0.0, 0.8, FRAC_PI_2];
const FAR_COLS: usize = 4;

/// The time-trial helmet's rings from the front to the tail (relative to
/// the skull's centre): z, top, bottom, half width.
const TT_RINGS: [(f32, f32, f32, f32); 10] = [
    (-0.124, 0.066, -0.044, 0.062),
    (-0.102, 0.104, -0.064, 0.086),
    (-0.068, 0.126, -0.082, 0.099),
    (-0.025, 0.135, -0.094, 0.105),
    (0.03, 0.128, -0.098, 0.104),
    (0.085, 0.11, -0.09, 0.093),
    (0.14, 0.072, -0.08, 0.073),
    (0.195, 0.02, -0.082, 0.05),
    (0.245, -0.035, -0.09, 0.03),
    (0.28, -0.068, -0.093, 0.016),
];
const TT_NOSE: Vec3 = Vec3::new(0.0, 0.012, -0.138);
const TT_TIP: Vec3 = Vec3::new(0.0, -0.088, 0.305);
/// How far the tail is turned down about the skull's centre (rad; < 0:
/// up): tuned so it runs along the rider's back in the TT position.
pub const TT_DROOP: f32 = -0.05;

/// The time-trial helmet's points (relative rings, the nose and the tail
/// tip as single-point rows): `sides` points round each ring.
pub fn tt_grid(skull: Vec3, detail: Detail) -> Grid {
    let (rings, sides): (Vec<_>, usize) = match detail {
        Detail::High => (TT_RINGS.to_vec(), 20),
        Detail::Low => (vec![TT_RINGS[2], TT_RINGS[5], TT_RINGS[8]], 8),
    };
    let turn = |q: Vec3| {
        let a = TT_DROOP * smoothstep(0.0, 0.3, q.z);
        skull + Quat::from_rotation_x(a) * q
    };
    let mut pts = vec![vec![turn(TT_NOSE); sides]];
    for (z, top, bottom, hw) in rings {
        let (cy, hh) = (0.5 * (top + bottom), 0.5 * (top - bottom));
        pts.push(
            (0..sides)
                .map(|k| {
                    let t = TAU * k as f32 / sides as f32;
                    turn(Vec3::new(hw * t.cos(), cy + hh * t.sin(), z))
                })
                .collect(),
        );
    }
    pts.push(vec![turn(TT_TIP); sides]);
    Grid { pts, wrap: true }
}

/// The time-trial helmet's cell at `at` (relative to the skull): the
/// visor round the front below the brow, the face opening and the open
/// underside down to the neck, two intakes over the brow.
fn tt_cell(rel: Vec3, hi: bool) -> Cell {
    let front = rel.z < -0.03;
    if (rel.y < -0.052 && rel.z < 0.14) || (front && rel.y < -0.035) {
        Cell::Skip
    } else if front && rel.y < 0.055 {
        Cell::Paint(LENS)
    } else if hi
        && (-0.115..-0.06).contains(&rel.z)
        && rel.y > 0.085
        && (0.022..0.06).contains(&rel.x.abs())
    {
        Cell::Vent
    } else {
        Cell::Paint(SHELL)
    }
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

/// The surface of helmet `h` and its cells (the far LOD: the shell only).
pub fn surface(h: Helmet, skull: Vec3, detail: Detail) -> (Grid, CellFn) {
    let hi = detail == Detail::High;
    if h == Helmet::ChristmasHat {
        let (grid, fur) = christmas_grid(skull, detail);
        return (
            grid,
            Box::new(move |r, _, _| {
                if r < fur {
                    Cell::Paint(FUR)
                } else {
                    Cell::Paint(FELT)
                }
            }),
        );
    }
    if h == Helmet::RedFedora {
        let (grid, dark) = fedora_grid(skull, detail);
        return (
            grid,
            Box::new(move |r, _, _| {
                if dark.contains(&r) {
                    Cell::Paint(DETAIL)
                } else {
                    Cell::Paint(FELT)
                }
            }),
        );
    }
    if h == Helmet::TimeTrial {
        return (
            tt_grid(skull, detail),
            Box::new(move |_, _, at| tt_cell(at - skull, hi)),
        );
    }
    let style = road_style(h, skull);
    if !hi {
        return (
            style.dome.grid(&FAR_LANES, FAR_COLS),
            Box::new(|_, _, _| Cell::Paint(SHELL)),
        );
    }
    (
        style.dome.grid(style.lanes, style.cols),
        Box::new(move |r, c, _| style.cell(r, c)),
    )
}

/// The retention band round the back of the head below the shell, its
/// dial at the back.
fn retention(p: &mut Parts, skull: Vec3) {
    let path: Vec<Vec3> = [-100.0f32, -66.0, -33.0, 0.0, 33.0, 66.0, 100.0]
        .iter()
        .map(|d| {
            let (s, c) = d.to_radians().sin_cos();
            skull + Vec3::new(0.08 * s, -0.066 + 0.046 * (1.0 - c), 0.02 + 0.092 * c)
        })
        .collect();
    p.slot(DETAIL).sweep(&path, &[0.0045; 7], 4, false);
    p.slot(DETAIL).tube(
        skull + Vec3::new(0.0, -0.066, 0.108),
        skull + Vec3::new(0.0, -0.066, 0.122),
        0.013,
        0.012,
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
/// lies flat on the skin under the chin.
fn straps(p: &mut Parts, skull: Vec3) {
    let f = crate::faces::Face::get();
    let shift = skull - f.skull();
    let on = |deg: f32, h: f32, out: f32| {
        let (at, n) = skin_at(f, deg.to_radians(), h);
        (at + shift + n * out, n)
    };
    for s in [-1.0f32, 1.0] {
        let v = |x: f32, y: f32, z: f32| skull + Vec3::new(s * x, y, z);
        let split = v(0.077, -0.056, -0.004);
        p.slot(DETAIL)
            .tube(v(0.085, 0.014, -0.04), split, 0.0035, 0.0035, 3, false);
        p.slot(DETAIL)
            .tube(v(0.083, -0.01, 0.05), split, 0.0035, 0.0035, 3, false);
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
    let (grid, cell) = surface(h, skull, detail);
    if h == Helmet::ChristmasHat {
        grid.emit(p, skull, 0.0, cell);
        let (centre, r) = christmas_pompom(skull);
        let (bands, sides) = if hi { (6, 10) } else { (3, 3) };
        p.slot(FUR)
            .ellipsoid(centre, Vec3::splat(r), Quat::IDENTITY, bands, sides);
        if hi {
            christmas_logo(p, skull);
        }
        return;
    }
    if h == Helmet::RedFedora {
        grid.emit(p, skull, 0.0, cell);
        if hi {
            let (centre, half, rot) = fedora_bow(skull);
            p.slot(DETAIL).cuboid(centre, half, rot);
        }
        return;
    }
    grid.emit(p, skull, if hi { RIM } else { 0.0 }, cell);
    if hi {
        if h != Helmet::TimeTrial {
            retention(p, skull);
        }
        straps(p, skull);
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
        let (g, cell) = surface(h, skull, Detail::High);
        g.triangles(skull, cell)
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
        let (g, cell) = surface(Helmet::TimeTrial, skull, Detail::High);
        let visor = g.triangles(skull, |r, c, at| match cell(r, c, at) {
            Cell::Paint(LENS) => Cell::Paint(LENS),
            _ => Cell::Skip,
        });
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
