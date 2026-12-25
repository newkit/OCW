//! The bodies of the cars and the van (spec 14 Phase 18, 18I *Shapes of the
//! cars*): sheet metal as a net instead of boxes. All shapes are our own and
//! generic – the proportions of a class, no make.
//!
//! A body is two nets, each drawn for one side and mirrored:
//!
//! - the **shell**, from the middle of the nose round the corner, along the
//!   side and round to the middle of the tail (columns), from the sill up
//!   over the shoulder (rows); on top of it the bonnet and the boot;
//! - the **house** on it, from the middle of the windscreen round to the
//!   middle of the rear window, and the roof.
//!
//! Lamps, grille and windows are cells of these nets drawn in their own
//! slots, so they lie in the body and end where its lines do. The columns
//! over a wheel stop at its arch; behind the arch is a housing, under the
//! body a floor.

use std::f32::consts::PI;

use glam::Vec3;

use super::{Build, ROOT, all, cuboid, lr, poly, sides, tri, v3};
use crate::mesh::Shape;

/// The rows of the shell: the floor's edge, the sill (at the axles' height,
/// where the arches begin), the bumpers' widest line, the lamps' lower and
/// upper edge (along the side the crease), the shoulder's two edges.
const ROWS: usize = 7;
const SILL: usize = 1;
const LAMP: usize = 3;
const CREASE: usize = 4;
const DECK: usize = 6;

/// A net's rows at one place: heights, how far they lie in from the widest
/// line (across), and from the nose or the tail (along).
#[derive(Debug, Clone, Copy)]
struct Station {
    y: [f32; ROWS],
    tuck: [f32; ROWS],
}

/// A body; metres, the front at −z.
pub(super) struct BodySpec {
    pub paint: u32,
    /// Half the width, the nose, the tail.
    w: f32,
    nose: f32,
    tail: f32,
    /// How far the rows of the nose and the tail lie behind it.
    nose_set: [f32; ROWS],
    tail_set: [f32; ROWS],
    /// How round the corners are in plan (the exponent: 2 an ellipse).
    round: [f32; 2],
    /// How far the corners reach along the side.
    corner: [f32; 2],
    front: Station,
    side: Station,
    rear: Station,
    /// The bonnet's, the belt's and the boot's height along the middle.
    deck: &'static [[f32; 2]],
    crown: f32,
    house: House,
    axle: f32,
    r: f32,
    tyre_w: f32,
    wheel_x: f32,
    /// The gap between the tyre and the arch.
    gap: f32,
    /// From this share of the half width out the lamps lie.
    lamps: [f32; 2],
    grille: f32,
    /// Black plastic round the arches (m wide).
    cladding: f32,
    rails: bool,
    spoiler: bool,
    van: bool,
    plate_y: [f32; 2],
    /// How far out the mirrors reach: half the vehicle's whole width, which
    /// the traffic drives with (`ocw_sim::traffic::around::body_size`).
    mirrors: f32,
}

/// The windows and the roof.
struct House {
    /// Half the width at the foot and at the roof.
    w: [f32; 2],
    /// The windscreen's middle at the foot and the top; its edge lies this
    /// far behind.
    screen: [f32; 2],
    bow: [f32; 2],
    /// The rear window's, its edges before its middle.
    back: [f32; 2],
    back_bow: [f32; 2],
    /// The pillar behind the front door (z of its two edges).
    b: [f32; 2],
    /// The end of the side windows at the foot and at the top.
    c: [f32; 2],
    /// The roof's height along the middle.
    roof: &'static [[f32; 2]],
    crown: f32,
    /// The windows' lower and upper edge (share of the height).
    pane: [f32; 2],
}

/// Where the lines are that the picture sheet draws on a body
/// (`ocw_render::traffic::sheet`), metres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BodyLines {
    /// The height of the belt under the windows in the middle.
    pub belt: f32,
    /// The crease along the doors.
    pub crease: f32,
    /// The front door's front, the pillar's middle, the rear door's end.
    pub doors: [f32; 3],
    /// The arches' radius.
    pub arch: f32,
    /// The nose's and the tail's rows: floor, sill, bumper, lamps' lower and
    /// upper edge, shoulder, deck.
    pub nose: [f32; 7],
    pub tail: [f32; 7],
    /// Half the width, and of the grille.
    pub half: f32,
    pub grille: f32,
    /// From the middle to the front and the rear lamps.
    pub lamps: [f32; 2],
    /// The windscreen's and the rear window's foot, the roof's ends, half
    /// the roof's width.
    pub foot: [f32; 2],
    pub roof: [f32; 2],
    pub roof_half: f32,
}

pub(super) const HATCHBACK: BodySpec = BodySpec {
    paint: 0x9E2B25,
    w: 0.905,
    nose: -1.995,
    tail: 1.95,
    nose_set: [0.10, 0.03, 0.0, 0.035, 0.085, 0.13, 0.21],
    tail_set: [0.12, 0.035, 0.0, 0.05, 0.10, 0.135, 0.175],
    round: [2.3, 2.7],
    corner: [0.34, 0.30],
    front: Station {
        y: [0.19, 0.31, 0.46, 0.585, 0.70, 0.745, 0.78],
        tuck: [0.05, 0.015, 0.0, 0.005, 0.02, 0.035, 0.07],
    },
    side: Station {
        y: [0.19, 0.31, 0.50, 0.68, 0.80, 0.90, 0.93],
        tuck: [0.055, 0.03, 0.010, 0.0, 0.006, 0.045, 0.085],
    },
    rear: Station {
        y: [0.25, 0.31, 0.50, 0.68, 0.88, 0.94, 0.97],
        tuck: [0.06, 0.02, 0.0, 0.008, 0.035, 0.055, 0.085],
    },
    deck: &[
        [-1.995, 0.735],
        [-1.70, 0.835],
        [-1.3, 0.905],
        [-0.85, 0.955],
        [0.0, 0.965],
        [1.95, 1.0],
    ],
    crown: 0.05,
    house: House {
        w: [0.785, 0.60],
        screen: [-1.03, -0.22],
        bow: [0.24, 0.13],
        back: [1.80, 1.37],
        back_bow: [0.13, 0.09],
        b: [0.16, 0.25],
        c: [1.17, 0.94],
        roof: &[[-0.22, 1.42], [0.30, 1.485], [0.75, 1.472], [1.39, 1.395]],
        crown: 0.05,
        pane: [0.09, 0.90],
    },
    axle: 1.275,
    r: 0.31,
    tyre_w: 0.185,
    wheel_x: 0.80,
    gap: 0.055,
    lamps: [0.60, 0.66],
    grille: 0.52,
    cladding: 0.0,
    rails: false,
    spoiler: true,
    van: false,
    plate_y: [0.40, 0.72],
    mirrors: 0.99,
};

pub(super) const SALOON: BodySpec = BodySpec {
    paint: 0x2E3F5C,
    w: 0.925,
    nose: -2.45,
    tail: 2.39,
    nose_set: [0.12, 0.03, 0.0, 0.03, 0.075, 0.12, 0.21],
    tail_set: [0.13, 0.04, 0.0, 0.03, 0.05, 0.075, 0.13],
    round: [2.4, 2.6],
    corner: [0.62, 0.55],
    front: Station {
        y: [0.18, 0.32, 0.45, 0.58, 0.69, 0.735, 0.77],
        tuck: [0.05, 0.015, 0.0, 0.005, 0.02, 0.035, 0.07],
    },
    side: Station {
        y: [0.18, 0.32, 0.50, 0.66, 0.78, 0.875, 0.905],
        tuck: [0.055, 0.03, 0.010, 0.0, 0.006, 0.05, 0.095],
    },
    rear: Station {
        y: [0.25, 0.32, 0.50, 0.70, 0.85, 0.90, 0.93],
        tuck: [0.06, 0.02, 0.0, 0.008, 0.03, 0.05, 0.085],
    },
    deck: &[
        [-2.45, 0.715],
        [-2.1, 0.81],
        [-1.6, 0.88],
        [-1.0, 0.93],
        [0.0, 0.94],
        [1.5, 0.985],
        [2.0, 0.985],
        [2.39, 0.96],
    ],
    crown: 0.045,
    house: House {
        w: [0.80, 0.60],
        screen: [-1.17, -0.30],
        bow: [0.24, 0.13],
        back: [1.72, 1.00],
        back_bow: [0.20, 0.12],
        b: [0.10, 0.19],
        c: [1.13, 0.72],
        roof: &[[-0.30, 1.38], [0.25, 1.44], [0.65, 1.425], [1.02, 1.375]],
        crown: 0.05,
        pane: [0.09, 0.90],
    },
    axle: 1.425,
    r: 0.32,
    tyre_w: 0.19,
    wheel_x: 0.825,
    gap: 0.05,
    lamps: [0.58, 0.55],
    grille: 0.50,
    cladding: 0.0,
    rails: false,
    spoiler: false,
    van: false,
    plate_y: [0.39, 0.76],
    mirrors: 1.02,
};

pub(super) const SUV: BodySpec = BodySpec {
    paint: 0x6B6F73,
    w: 0.965,
    nose: -2.335,
    tail: 2.325,
    nose_set: [0.15, 0.05, 0.0, 0.015, 0.045, 0.08, 0.17],
    tail_set: [0.16, 0.06, 0.0, 0.035, 0.075, 0.10, 0.145],
    round: [2.6, 3.0],
    corner: [0.50, 0.42],
    front: Station {
        y: [0.27, 0.37, 0.58, 0.75, 0.87, 0.94, 0.98],
        tuck: [0.05, 0.02, 0.0, 0.0, 0.012, 0.03, 0.07],
    },
    side: Station {
        y: [0.27, 0.37, 0.56, 0.78, 0.92, 1.03, 1.065],
        tuck: [0.06, 0.035, 0.015, 0.0, 0.004, 0.04, 0.085],
    },
    rear: Station {
        y: [0.33, 0.37, 0.60, 0.80, 1.04, 1.10, 1.13],
        tuck: [0.06, 0.02, 0.0, 0.005, 0.03, 0.05, 0.08],
    },
    deck: &[
        [-2.335, 0.945],
        [-2.0, 1.03],
        [-1.5, 1.075],
        [-0.95, 1.105],
        [0.0, 1.11],
        [2.325, 1.15],
    ],
    crown: 0.045,
    house: House {
        w: [0.845, 0.68],
        screen: [-1.05, -0.42],
        bow: [0.23, 0.13],
        back: [2.18, 1.95],
        back_bow: [0.12, 0.09],
        b: [0.10, 0.20],
        c: [1.66, 1.57],
        roof: &[[-0.42, 1.60], [0.2, 1.675], [1.2, 1.685], [1.97, 1.645]],
        crown: 0.045,
        pane: [0.10, 0.89],
    },
    axle: 1.375,
    r: 0.37,
    tyre_w: 0.21,
    wheel_x: 0.85,
    gap: 0.06,
    lamps: [0.60, 0.70],
    grille: 0.54,
    cladding: 0.055,
    rails: true,
    spoiler: true,
    van: false,
    plate_y: [0.50, 0.82],
    mirrors: 1.07,
};

pub(super) const VAN: BodySpec = BodySpec {
    paint: 0xE6E7E3,
    w: 1.02,
    nose: -2.80,
    tail: 2.64,
    nose_set: [0.11, 0.04, 0.0, 0.03, 0.10, 0.17, 0.27],
    tail_set: [0.05, 0.02, 0.0, 0.02, 0.025, 0.03, 0.035],
    round: [2.6, 3.6],
    corner: [0.64, 0.12],
    front: Station {
        y: [0.24, 0.34, 0.56, 0.74, 0.94, 1.0, 1.04],
        tuck: [0.05, 0.02, 0.0, 0.0, 0.02, 0.04, 0.085],
    },
    side: Station {
        y: [0.27, 0.34, 0.60, 0.80, 1.00, 1.13, 1.17],
        tuck: [0.04, 0.02, 0.0, 0.002, 0.006, 0.010, 0.016],
    },
    rear: Station {
        y: [0.30, 0.34, 0.54, 0.80, 1.00, 1.13, 1.17],
        tuck: [0.04, 0.02, 0.0, 0.002, 0.006, 0.010, 0.016],
    },
    deck: &[
        [-2.80, 0.98],
        [-2.45, 1.12],
        [-2.05, 1.22],
        [-1.6, 1.24],
        [2.64, 1.24],
    ],
    crown: 0.06,
    house: House {
        w: [1.00, 0.90],
        screen: [-2.16, -1.36],
        bow: [0.26, 0.17],
        back: [2.59, 2.55],
        back_bow: [0.035, 0.035],
        b: [-0.96, -0.90],
        c: [2.2, 2.2],
        roof: &[
            [-1.36, 2.33],
            [-0.8, 2.45],
            [0.5, 2.48],
            [2.0, 2.47],
            [2.60, 2.43],
        ],
        crown: 0.05,
        pane: [0.06, 0.88],
    },
    axle: 1.70,
    r: 0.34,
    tyre_w: 0.19,
    wheel_x: 0.92,
    gap: 0.06,
    lamps: [0.62, 0.88],
    grille: 0.50,
    cladding: 0.0,
    rails: false,
    spoiler: false,
    van: true,
    plate_y: [0.45, 0.42],
    mirrors: 1.19,
};

/// A smooth curve through `keys` (z, y) that does not swing past them.
fn curve(keys: &[[f32; 2]], z: f32) -> f32 {
    let last = keys.len() - 1;
    if z <= keys[0][0] {
        return keys[0][1];
    }
    if z >= keys[last][0] {
        return keys[last][1];
    }
    let slope = |i: usize| (keys[i + 1][1] - keys[i][1]) / (keys[i + 1][0] - keys[i][0]);
    let tangent = |i: usize| {
        if i == 0 {
            slope(0)
        } else if i == last {
            slope(last - 1)
        } else {
            let (a, b) = (slope(i - 1), slope(i));
            if a * b <= 0.0 {
                0.0
            } else {
                2.0 * a * b / (a + b)
            }
        }
    };
    let i = keys
        .iter()
        .rposition(|k| k[0] <= z)
        .unwrap_or(0)
        .min(last - 1);
    let h = keys[i + 1][0] - keys[i][0];
    let t = (z - keys[i][0]) / h;
    let (t2, t3) = (t * t, t * t * t);
    keys[i][1] * (2.0 * t3 - 3.0 * t2 + 1.0)
        + tangent(i) * h * (t3 - 2.0 * t2 + t)
        + keys[i + 1][1] * (3.0 * t2 - 2.0 * t3)
        + tangent(i + 1) * h * (t3 - t2)
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// One column of the shell.
#[derive(Clone)]
struct Column {
    p: Vec<Vec3>,
    /// The share of the half width (corners: < 1), and which end it is.
    share: f32,
    front: bool,
    /// Over which wheel (its z).
    arch: Option<f32>,
}

/// How finely a level is drawn.
struct Detail {
    nose: &'static [f32],
    tail: &'static [f32],
    arch: usize,
    rows: &'static [usize],
    across: &'static [f32],
    screen: &'static [f32],
    house_rows: usize,
}

const NEAR: Detail = Detail {
    nose: &[0.0, 0.28, 0.0, 0.76, 0.88, 0.96],
    tail: &[0.0, 0.28, 0.0, 0.78, 0.90, 0.97],
    arch: 12,
    rows: &[0, 1, 2, 3, 4, 5, 6],
    across: &[0.7, 0.36, 0.0],
    screen: &[0.0, 0.36, 0.70, 0.93],
    house_rows: 3,
};

const FAR: Detail = Detail {
    nose: &[0.0, 0.0, 0.93],
    tail: &[0.0, 0.0],
    arch: 4,
    rows: &[0, 3, 4, 6],
    across: &[0.0],
    screen: &[0.0, 0.93],
    house_rows: 1,
};

/// Draws a quad of both sides (its corners on the right one: up the first
/// column, down the second).
fn both(s: &mut Shape, q: [Vec3; 4]) {
    quad(s, q, 1.0);
    quad(s, q, -1.0);
}

/// Of one side (`x`): cut along the shorter diagonal.
fn quad(s: &mut Shape, q: [Vec3; 4], x: f32) {
    let [a, b, c, d] = q.map(|p| v3(p.x * x, p.y, p.z));
    let t = if (c - a).length_squared() <= (d - b).length_squared() {
        [[a, b, c], [a, c, d]]
    } else {
        [[a, b, d], [b, c, d]]
    };
    for [a, b, c] in t {
        if x > 0.0 {
            tri(s, a, b, c);
        } else {
            tri(s, a, c, b);
        }
    }
}

impl BodySpec {
    fn arch_r(&self) -> f32 {
        self.r + self.gap
    }

    /// The rows at `z` along the body.
    fn station(&self, z: f32) -> Station {
        let nose = 1.0 - smooth(self.nose, -self.axle + 0.1, z);
        let tail = smooth(self.axle - 0.1, self.tail, z);
        let of = |f: f32, s: f32, r: f32| s + (f - s) * nose + (r - s) * tail;
        let mut out = self.side;
        for j in 0..ROWS {
            out.y[j] = of(self.front.y[j], self.side.y[j], self.rear.y[j]);
            out.tuck[j] = of(self.front.tuck[j], self.side.tuck[j], self.rear.tuck[j]);
        }
        out
    }

    /// The bonnet, the belt and the boot at a place.
    fn deck_y(&self, x: f32, z: f32) -> f32 {
        curve(self.deck, z) - self.crown * (x.abs() / self.w).powf(2.2)
    }

    /// How far the side lies out at `z` before its rows' tuck: a little
    /// barrel-shaped in plan.
    fn plan(&self, z: f32) -> f32 {
        self.w - 0.012 * (z / self.axle).powi(2).min(2.0)
    }

    /// The side's surface at a height.
    fn side_x(&self, z: f32, y: f32) -> f32 {
        let s = self.station(z);
        let mut tuck = s.tuck[DECK];
        for j in 0..ROWS - 1 {
            if y <= s.y[j + 1] {
                let t = ((y - s.y[j]) / (s.y[j + 1] - s.y[j])).clamp(0.0, 1.0);
                tuck = mix(s.tuck[j], s.tuck[j + 1], t);
                break;
            }
        }
        self.plan(z) - tuck
    }

    /// A column round the nose or the tail at `share` of the half width.
    fn end(&self, front: bool, share: f32, rows: &[usize]) -> Column {
        let k = usize::from(!front);
        let (tip, set, dir) = if front {
            (self.nose, &self.nose_set, 1.0)
        } else {
            (self.tail, &self.tail_set, -1.0)
        };
        let n = self.round[k];
        let end_z = tip + dir * self.corner[k];
        let back = 1.0 - (1.0 - share.powf(n)).powf(1.0 / n);
        let st = self.station(tip + dir * self.corner[k] * back);
        let p = rows
            .iter()
            .map(|&j| {
                let z0 = tip + dir * set[j];
                let z = mix(z0, end_z, back);
                let x = share * (self.plan(end_z) - st.tuck[j]);
                let y = if j >= DECK - 1 {
                    self.deck_y(x, z) - if j == DECK { 0.0 } else { 0.035 }
                } else {
                    st.y[j]
                };
                v3(x, y, z)
            })
            .collect();
        Column {
            p,
            share,
            front,
            arch: None,
        }
    }

    /// A column of the side at `z`; over a wheel its rows end at the arch.
    fn along(&self, z: f32, arch: Option<f32>, rows: &[usize]) -> Column {
        let st = self.station(z);
        let edge =
            arch.map(|zc| self.r + (self.arch_r().powi(2) - (z - zc).powi(2)).max(0.0).sqrt());
        let p = rows
            .iter()
            .map(|&j| {
                let mut y = if j >= DECK - 1 {
                    let x = self.plan(z) - st.tuck[j];
                    self.deck_y(x, z) - if j == DECK { 0.0 } else { 0.035 }
                } else {
                    st.y[j]
                };
                if let Some(e) = edge
                    && j >= SILL
                {
                    y = y.max(e);
                }
                let x = if j == DECK {
                    self.plan(z) - st.tuck[j]
                } else {
                    self.side_x(z, y)
                };
                // The wing swells a little over the wheel.
                let swell = edge.map_or(0.0, |e| {
                    0.012 * (1.0 - ((y - e).abs() / 0.14).clamp(0.0, 1.0))
                });
                v3(x + swell, y, z)
            })
            .collect();
        Column {
            p,
            share: 1.0,
            front: z < 0.0,
            arch,
        }
    }

    /// The shell's columns from the nose to the tail.
    fn columns(&self, d: &Detail) -> Vec<Column> {
        let r = self.arch_r();
        let mut out = Vec::new();
        for (i, s) in d.nose.iter().enumerate() {
            // (A place of 0 after the first: where the lamps begin.)
            let s = if i > 0 && *s == 0.0 {
                self.lamps[0]
            } else {
                *s
            };
            out.push(self.end(true, s, d.rows));
        }
        out.push(self.end(true, 1.0, d.rows));
        let arch = |out: &mut Vec<Column>, zc: f32| {
            for k in 0..=d.arch {
                let a = PI * k as f32 / d.arch as f32;
                out.push(self.along(zc - r * a.cos(), Some(zc), d.rows));
            }
        };
        arch(&mut out, -self.axle);
        out.push(self.along(0.5 * (self.house.b[0] + self.house.b[1]), None, d.rows));
        arch(&mut out, self.axle);
        out.push(self.end(false, 1.0, d.rows));
        for (i, s) in d.tail.iter().enumerate().rev() {
            let s = if i > 0 && *s == 0.0 {
                self.lamps[1]
            } else {
                *s
            };
            out.push(self.end(false, s, d.rows));
        }
        out
    }

    /// What the picture sheet draws its lines from.
    pub(super) fn lines(&self) -> BodyLines {
        let h = &self.house;
        let mid = 0.5 * (h.b[0] + h.b[1]);
        let rows = |s: &Station, z: f32| {
            let mut y = s.y;
            y[DECK] = self.deck_y(0.0, z);
            y[DECK - 1] = y[DECK] - 0.035;
            y
        };
        BodyLines {
            belt: self.deck_y(h.w[0], mid),
            crease: self.side.y[CREASE],
            doors: [-self.axle + self.arch_r() + 0.05, mid, self.axle],
            arch: self.arch_r(),
            nose: rows(&self.front, self.nose + self.nose_set[DECK]),
            tail: rows(&self.rear, self.tail - self.tail_set[DECK]),
            half: self.w,
            grille: self.grille * self.w,
            lamps: self.lamps.map(|s| s * self.w),
            foot: [h.screen[0], h.back[0]],
            roof: [h.screen[1], h.back[1]],
            roof_half: h.w[1],
        }
    }
}

/// Draws a body with its wheels and lamps.
pub(super) fn body(b: &mut Build, s: &BodySpec) {
    let far = b.far();
    let d = if far { &FAR } else { &NEAR };
    b.paint("body", s.paint);
    let cols = s.columns(d);
    let row = |j: usize| d.rows.iter().position(|r| *r == j).unwrap_or(0);
    let (lamp0, lamp1) = (row(LAMP), row(CREASE));
    let n_front = d.nose.len();
    let n_rear = cols.len() - 1 - d.tail.len();
    // Which cells are what.
    let first = |front: bool, c: usize| {
        let (p, q) = (&cols[c], &cols[c + 1]);
        p.front == front
            && q.front == front
            && p.share.min(q.share) >= s.lamps[usize::from(!front)] - 1e-4
    };
    let is_lamp = |c: usize, r: usize| {
        if r < lamp0 || r >= lamp1 {
            return None;
        }
        // (The head lamps run on into the wings.)
        if c <= n_front && first(true, c) && cols[c + 1].arch.is_none() {
            Some(true)
        } else if c + 1 >= n_rear && c >= 1 && first(false, c) && cols[c].arch.is_none() {
            Some(false)
        } else {
            None
        }
    };
    let cell = |c: usize, r: usize| {
        [
            cols[c].p[r],
            cols[c].p[r + 1],
            cols[c + 1].p[r + 1],
            cols[c + 1].p[r],
        ]
    };
    let mut lens: [Vec<[Vec3; 4]>; 2] = [Vec::new(), Vec::new()];
    for c in 0..cols.len() - 1 {
        let over = cols[c].arch.is_some() && cols[c].arch == cols[c + 1].arch;
        for r in 0..d.rows.len() - 1 {
            if over && d.rows[r + 1] <= SILL {
                continue;
            }
            let q = cell(c, r);
            if let Some(front) = is_lamp(c, r) {
                lens[usize::from(!front)].push(q);
                continue;
            }
            let low = d.rows[r + 1] <= SILL;
            let grille = !far
                && c < n_front
                && cols[c + 1].share <= s.lamps[0] + 1e-4
                && ((r == lamp0) || (d.rows[r] == SILL && cols[c + 1].share < 0.99));
            // (The lower opening lies under the bumper's line.)
            let slot = if low || grille || (s.van && d.rows[r + 1] <= 2 && c >= n_rear) {
                "trim"
            } else {
                "body"
            };
            both(b.root().slot(slot), q);
        }
    }
    lamps(b, s, &lens);
    deck(b, s, &cols, d);
    house(b, s, d);
    // Under the body: the floor, and between the wheels their housings.
    let r = s.arch_r();
    let inner = s.wheel_x - s.tyre_w * 0.5 - 0.10;
    for w in cols.windows(2) {
        let over = w[0].arch.is_some() && w[0].arch == w[1].arch;
        let at = |c: &Column| {
            if over {
                v3(inner, s.side.y[0], c.p[0].z)
            } else {
                c.p[0]
            }
        };
        let (p, q) = (at(&w[0]), at(&w[1]));
        // (One quad over the whole width.)
        poly(
            b.root().slot("trim"),
            &[p, q, v3(-q.x, q.y, q.z), v3(-p.x, p.y, p.z)],
            -Vec3::Y,
        );
        if !over {
            // The sill's end towards the wheel.
            for (c, k) in [(&w[0], 1.0), (&w[1], -1.0)] {
                if c.arch.is_some() && !far {
                    let (a, e) = (c.p[0], c.p[1]);
                    let deep = |p: Vec3| v3(inner, p.y, p.z);
                    for x in [1.0, -1.0] {
                        let q = [deep(a), a, e, deep(e)].map(|p| v3(p.x * x, p.y, p.z));
                        poly(b.root().slot("trim"), &q, Vec3::Z * -k);
                    }
                }
            }
            continue;
        }
        let zc = w[0].arch.unwrap_or(0.0);
        // The arch's edge (the lowest row there), its lip and the housing.
        let k = d.rows.iter().position(|r| *r >= SILL).unwrap_or(0);
        let (e, f) = (w[0].p[k], w[1].p[k]);
        let lip = |p: Vec3| v3(p.x - 0.035, p.y, p.z);
        let deep = |p: Vec3| v3(inner, p.y, p.z);
        if !far {
            if s.cladding == 0.0 {
                both(b.root().slot("body"), [lip(e), e, f, lip(f)]);
            }
            both(b.root().slot("trim"), [deep(e), lip(e), lip(f), deep(f)]);
        } else {
            both(b.root().slot("trim"), [deep(e), e, f, deep(f)]);
        }
        let foot = |p: Vec3| v3(inner, s.side.y[0], p.z);
        both(b.root().slot("trim"), [foot(e), deep(e), deep(f), foot(f)]);
        if s.cladding > 0.0 && !far {
            let out = |p: Vec3, by: f32, x: f32| {
                let v = v3(0.0, p.y - s.r, p.z - zc) / r;
                v3(p.x + x, p.y, p.z) + v * by
            };
            let (a, c) = (0.0, s.cladding);
            both(
                b.root().slot("trim"),
                [
                    out(e, a, 0.014),
                    out(e, c, 0.010),
                    out(f, c, 0.010),
                    out(f, a, 0.014),
                ],
            );
            both(
                b.root().slot("trim"),
                [
                    out(e, c, 0.010),
                    out(e, c + 0.008, -0.012),
                    out(f, c + 0.008, -0.012),
                    out(f, c, 0.010),
                ],
            );
            both(
                b.root().slot("trim"),
                [lip(e), out(e, a, 0.014), out(f, a, 0.014), lip(f)],
            );
        }
    }
    for (name, x, z) in [
        ("wheel_fl", -1.0, -s.axle),
        ("wheel_fr", 1.0, -s.axle),
        ("wheel_rl", -1.0, s.axle),
        ("wheel_rr", 1.0, s.axle),
    ] {
        b.wheel(name, ROOT, v3(x * s.wheel_x, s.r, z), x, s.r, s.tyre_w);
    }
    if !far {
        fittings(b, s);
    }
}

/// The lamps: the body's own cells as lenses, the indicators a band on them.
fn lamps(b: &mut Build, s: &BodySpec, lens: &[Vec<[Vec3; 4]>; 2]) {
    for (k, (name, slot, ind)) in [("head", "light_head", "f"), ("brake", "light_brake", "r")]
        .into_iter()
        .enumerate()
    {
        let cells = &lens[k];
        let (lo, hi) = cells.iter().flatten().fold(
            (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)),
            |(l, h), p| (l.min(*p), h.max(*p)),
        );
        // A band along the lens (share of its height), a little before it.
        let band = if k == 0 { [0.0, 0.20] } else { [0.36, 0.62] };
        sides(|x| {
            let at = (lo + hi) * 0.5 * v3(x, 1.0, 1.0);
            let side = lr(x);
            let p = b.part(&format!("light_{name}_{side}"), ROOT, at);
            for q in cells {
                quad(p.slot(slot), *q, x);
            }
            // The indicator: the outer half of the band.
            let mut strip = Vec::new();
            for q in cells {
                let [a, u, v, d] = *q;
                let n = (u - a).cross(d - a).normalize_or(Vec3::X) * 0.004;
                strip.push([
                    a.lerp(u, band[0]) + n,
                    a.lerp(u, band[1]) + n,
                    d.lerp(v, band[1]) + n,
                    d.lerp(v, band[0]) + n,
                ]);
            }
            let keep: Vec<_> = if strip.len() > 1 && !s.van {
                let skip = strip.len().div_ceil(3);
                if k == 0 {
                    strip[skip..].to_vec()
                } else {
                    strip[..strip.len() - skip].to_vec()
                }
            } else {
                strip
            };
            let n = keep.len().max(1) as f32 * 4.0;
            let c = keep.iter().flatten().sum::<Vec3>() / n * v3(x, 1.0, 1.0);
            let p = b.part(&format!("light_indicator_{ind}{side}"), ROOT, c);
            for q in keep {
                quad(p.slot("light_indicator"), q, x);
            }
        });
    }
}

/// The bonnet, the boot and the ledge under the windows.
fn deck(b: &mut Build, s: &BodySpec, cols: &[Column], d: &Detail) {
    let h = &s.house;
    let cabin = [
        h.screen[0] + h.bow[0] + 0.12,
        h.back[0] - h.back_bow[0] - 0.12,
    ];
    for w in cols.windows(2) {
        let (p, q) = (*w[0].p.last().unwrap(), *w[1].p.last().unwrap());
        let inside = |z: f32| z > cabin[0] && z < cabin[1];
        if inside(p.z) && inside(q.z) {
            let in_ = |p: Vec3| {
                let x = (h.w[0] - 0.05).min(p.x);
                v3(x, s.deck_y(x, p.z), p.z)
            };
            both(b.root().slot("body"), [p, in_(p), in_(q), q]);
            continue;
        }
        let at = |p: Vec3, k: f32| v3(p.x * k, s.deck_y(p.x * k, p.z), p.z);
        let mut k0 = 1.0;
        for &k in d.across {
            both(
                b.root().slot("body"),
                [at(p, k0), at(p, k), at(q, k), at(q, k0)],
            );
            k0 = k;
        }
    }
}

/// A column of the house: its foot, its top, the way inwards.
#[derive(Clone, Copy)]
struct Post {
    foot: [f32; 2],
    top: [f32; 2],
    inward: [f32; 2],
    /// What the cell up to the next one is.
    slot: &'static str,
}

fn posts(s: &BodySpec, d: &Detail) -> Vec<Post> {
    let h = &s.house;
    let mut out = Vec::new();
    let n = d.screen.len();
    let screen = |k: f32, i: usize| h.screen[i] + h.bow[i] * (k / 0.93).powi(2);
    let back = |k: f32, i: usize| h.back[i] - h.back_bow[i] * (k / 0.93).powi(2);
    for (i, &k) in d.screen.iter().enumerate() {
        out.push(Post {
            foot: [k * h.w[0], screen(k, 0)],
            top: [k * h.w[1], screen(k, 1)],
            inward: if i + 1 < n { [0.0, 1.0] } else { [-0.3, 0.95] },
            slot: if i + 1 < n { "glass" } else { "body" },
        });
    }
    let edge = [screen(0.93, 0), screen(0.93, 1)];
    if d.house_rows > 1 {
        out.push(Post {
            foot: [0.985 * h.w[0], edge[0] + 0.045],
            top: [0.985 * h.w[1], edge[1] + 0.045],
            inward: [-0.8, 0.6],
            slot: "body",
        });
    }
    // The side: windows, the black pillar between the doors.
    let mut side = |foot: f32, top: f32, slot: &'static str| {
        out.push(Post {
            foot: [h.w[0], foot],
            top: [h.w[1], top],
            inward: [-1.0, 0.0],
            slot,
        });
    };
    side(edge[0] + 0.10, edge[1] + 0.10, "glass");
    if s.van {
        side(h.b[0], h.b[0], "body");
        side(0.6, 0.6, "body");
    } else {
        side(h.b[0], h.b[0], "trim");
        side(h.b[1], h.b[1], "glass");
    }
    side(h.c[0], h.c[1], "body");
    let edge = [back(0.93, 0), back(0.93, 1)];
    if d.house_rows > 1 {
        out.push(Post {
            foot: [0.985 * h.w[0], edge[0] - 0.045],
            top: [0.985 * h.w[1], edge[1] - 0.045],
            inward: [-0.8, -0.6],
            slot: "body",
        });
    }
    for (i, &k) in d.screen.iter().enumerate().rev() {
        out.push(Post {
            foot: [k * h.w[0], back(k, 0)],
            top: [k * h.w[1], back(k, 1)],
            inward: if i + 1 < n {
                [0.0, -1.0]
            } else {
                [-0.3, -0.95]
            },
            slot: if s.van { "body" } else { "glass" },
        });
    }
    out
}

/// The windows, the pillars and the roof.
fn house(b: &mut Build, s: &BodySpec, d: &Detail) {
    let h = &s.house;
    let roof = |x: f32, z: f32| curve(h.roof, z) - h.crown * (x.abs() / h.w[1]).powi(2);
    let near = d.house_rows > 1;
    let shares: &[f32] = if near {
        &[0.0, h.pane[0], 0.5, h.pane[1], 1.0]
    } else {
        &[0.0, h.pane[0], h.pane[1], 1.0]
    };
    let col = |p: &Post| -> Vec<Vec3> {
        let foot = v3(p.foot[0], s.deck_y(p.foot[0], p.foot[1]) - 0.012, p.foot[1]);
        let top = v3(p.top[0], roof(p.top[0], p.top[1]) - 0.03, p.top[1]);
        let inward = v3(p.inward[0], 0.0, p.inward[1]);
        // The panes bulge, the roof's edge is round.
        let bulge = if s.van { 0.012 } else { 0.028 };
        let mut c: Vec<Vec3> = shares
            .iter()
            .map(|t| foot.lerp(top, *t) - inward * (bulge * 4.0 * t * (1.0 - t)))
            .collect();
        let e = top + inward * 0.05;
        c.push(v3(e.x, roof(e.x, e.z), e.z));
        for k in d.across {
            c.push(v3(e.x * k, roof(e.x * k, e.z), e.z));
        }
        c
    };
    let posts = posts(s, d);
    let cols: Vec<Vec<Vec3>> = posts.iter().map(col).collect();
    let panes = shares.len() - 2;
    for (c, w) in cols.windows(2).enumerate() {
        for r in 0..w[0].len() - 1 {
            let q = [w[0][r], w[0][r + 1], w[1][r + 1], w[1][r]];
            let slot = match (r, posts[c].slot) {
                // The rubber under the windows.
                (0, "body") => "body",
                (0, _) => "trim",
                (r, slot) if r < panes + 1 && r < shares.len() - 2 => slot,
                _ => "body",
            };
            both(b.root().slot(slot), q);
        }
    }
    if !near {
        return;
    }
    if s.spoiler {
        // The roof's lip over the rear window: it leaves the roof at its last
        // row, goes on with its fall and hangs back over the glass.
        let at = |k: f32| {
            let (x, z) = (k * h.w[1], h.back[1] - h.back_bow[1] * (k / 0.93).powi(2));
            let e = z - 0.05;
            let fall = (roof(x, e - 0.20) - roof(x, e)) / 0.20;
            let reach = 0.21 - 0.05 * (k / 0.93).powi(2);
            let tip = v3(x * 0.985, roof(x, e) - fall * reach - 0.006, e + reach);
            [
                v3(x, roof(x, e), e),
                tip,
                tip - Vec3::Y * 0.028,
                v3(x, roof(x, z) - 0.034, z),
            ]
        };
        for w in d.screen.windows(2) {
            let (p, q) = (at(w[0]), at(w[1]));
            for (r, slot) in ["body", "body", "trim"].into_iter().enumerate() {
                both(b.root().slot(slot), [p[r], p[r + 1], q[r + 1], q[r]]);
            }
        }
        let e = at(d.screen[d.screen.len() - 1]);
        both(b.root().slot("body"), [e[3], e[0], e[1], e[2]]);
    }
    if s.rails {
        // The rails on the roof: a bar on three feet.
        let x = h.w[1] - 0.09;
        let (z0, z1) = (h.screen[1] + 0.32, h.back[1] - 0.22);
        sides(|side| {
            let n = 4;
            let p = |k: usize, w: f32, up: f32| {
                let z = mix(z0, z1, k as f32 / n as f32);
                let ends = if k == 0 || k == n { 0.0 } else { 1.0 };
                v3(side * (x + w), roof(x, z) + up * ends + 0.004, z)
            };
            for k in 0..n {
                let c = [
                    p(k, -0.016, 0.022),
                    p(k, 0.016, 0.022),
                    p(k + 1, 0.016, 0.022),
                    p(k + 1, -0.016, 0.022),
                    p(k, -0.012, 0.05),
                    p(k, 0.012, 0.05),
                    p(k + 1, 0.012, 0.05),
                    p(k + 1, -0.012, 0.05),
                ];
                let mid = c.iter().copied().sum::<Vec3>() / 8.0;
                for f in [[4, 5, 6, 7], [0, 1, 2, 3], [1, 2, 6, 5], [3, 0, 4, 7]] {
                    let q = f.map(|i: usize| c[i]);
                    let m = q.iter().copied().sum::<Vec3>() / 4.0;
                    poly(b.root().slot("trim"), &q, m - mid);
                }
            }
        });
    }
}

/// Mirrors, handles, plates, and the van's seams.
fn fittings(b: &mut Build, s: &BodySpec) {
    let h = &s.house;
    // A plate on its holder before the bumper, at the back in the tailgate.
    for (k, (tip, set, st)) in [
        (s.nose, &s.nose_set, &s.front),
        (s.tail, &s.tail_set, &s.rear),
    ]
    .into_iter()
    .enumerate()
    {
        let y = s.plate_y[k];
        let dir = if k == 0 { 1.0 } else { -1.0 };
        // The farthest out of what lies behind it.
        let mut z0 = f32::MAX;
        for j in 0..ROWS - 1 {
            for t in [0.0, 0.25, 0.5, 0.75, 1.0] {
                if (mix(st.y[j], st.y[j + 1], t) - y).abs() < 0.075 {
                    z0 = z0.min(mix(set[j], set[j + 1], t));
                }
            }
        }
        let z = tip + dir * (z0 - 0.006);
        cuboid(
            b.root(),
            all("trim"),
            v3(0.0, y, z),
            v3(0.272, 0.066, 0.008),
        );
        cuboid(
            b.root(),
            all("plate"),
            v3(0.0, y, z - dir * 0.009),
            v3(0.26, 0.055, 0.004),
        );
    }
    let edge = [h.screen[0] + h.bow[0], h.screen[1] + h.bow[1]];
    sides(|x| {
        // The mirror: a rounded shell, wider behind, on its foot.
        let (mut at, r) = if s.van {
            (
                v3(h.w[0] + 0.13, 1.60, edge[0] + 0.18),
                v3(0.085, 0.15, 0.06),
            )
        } else {
            let z = edge[0] + 0.17;
            (
                v3(h.w[0] + 0.115, s.deck_y(h.w[0], z) + 0.115, z),
                v3(0.085, 0.062, 0.065),
            )
        };
        // (Its ring's outermost corner, at 18 degrees.)
        let (c, n) = ((PI / 10.0).cos(), (PI / 10.0).sin());
        at.x = s.mirrors - r.x * c * (c.powi(4) + n.powi(4)).powf(-0.25);
        let ring = |z: f32, k: f32| -> Vec<Vec3> {
            (0..10)
                .map(|i| {
                    let a = PI * (2 * i + 1) as f32 / 10.0;
                    // A rounded rectangle.
                    let (c, n) = (a.cos(), a.sin());
                    let m = (c.abs().powi(4) + n.abs().powi(4)).powf(-0.25);
                    v3(
                        at.x + r.x * k * c * m,
                        at.y + r.y * k * n * m,
                        at.z + r.z * z,
                    )
                })
                .collect()
        };
        let slot = if s.van { "trim" } else { "body" };
        let rings = [
            ring(-1.0, 0.45),
            ring(-0.6, 0.82),
            ring(0.1, 1.0),
            ring(0.9, 0.97),
        ];
        for w in rings.windows(2) {
            for i in 0..10 {
                let k = (i + 1) % 10;
                let q = [w[0][i], w[1][i], w[1][k], w[0][k]].map(|p| p * v3(x, 1.0, 1.0));
                let mid = q.iter().copied().sum::<Vec3>() / 4.0;
                let out = mid - at * v3(x, 1.0, 1.0);
                poly(b.root().slot(slot), &q, v3(out.x, out.y, 0.0));
            }
        }
        let flat = |r: &[Vec3]| -> Vec<Vec3> { r.iter().map(|p| *p * v3(x, 1.0, 1.0)).collect() };
        poly(b.root().slot(slot), &flat(&rings[0]), -Vec3::Z);
        poly(b.root().slot("metal"), &flat(&rings[3]), Vec3::Z);
        let arm = if s.van {
            [1.52, 1.68]
        } else {
            [at.y - 0.05, at.y - 0.02]
        };
        for y in arm {
            cuboid(
                b.root(),
                all("trim"),
                v3(x * (h.w[0] + 0.03), y, at.z - 0.01),
                v3(0.055, 0.012, 0.022),
            );
            if !s.van {
                break;
            }
        }
        // The doors' handles.
        let y = s.side.y[CREASE] + if s.van { 0.075 } else { 0.035 };
        let zs: &[f32] = if !s.van {
            &[h.b[0] - 0.13, s.axle - 0.20]
        } else if x > 0.0 {
            &[h.b[0] - 0.14, h.b[1] + 0.16]
        } else {
            &[h.b[0] - 0.14]
        };
        for &z in zs {
            let c = v3(x * (s.side_x(z, y) + 0.012), y, z);
            cuboid(
                b.root(),
                all(if s.van { "trim" } else { "body" }),
                c,
                v3(0.012, 0.013, 0.095),
            );
        }
    });
    if s.van {
        van_doors(b, s);
    }
}

/// The van's sliding door on the right and the two doors at the back: gaps
/// and rails that stand upright.
fn van_doors(b: &mut Build, s: &BodySpec) {
    let h = &s.house;
    let roof = |x: f32, z: f32| curve(h.roof, z) - h.crown * (x.abs() / h.w[1]).powi(2);
    let foot = |z: f32| s.deck_y(h.w[0], z) - 0.012;
    // The side's surface up to the roof.
    let at = |z: f32, y: f32| {
        let y0 = foot(z);
        if y <= y0 {
            return v3(s.side_x(z, y), y, z);
        }
        let t = (y - y0) / (roof(h.w[1], z) - 0.03 - y0);
        v3(mix(h.w[0], h.w[1], t) + 0.012 * 4.0 * t * (1.0 - t), y, z)
    };
    let lift = Vec3::X * 0.0035;
    let ys = [0.36, 0.60, 0.80, 1.00, 1.12, 1.24, 1.55, 1.80, 2.05, 2.27];
    for z in [h.b[1] + 0.05, 0.36] {
        for w in ys.windows(2) {
            let q = [
                at(z, w[0]),
                at(z, w[1]),
                at(z + 0.009, w[1]),
                at(z + 0.009, w[0]),
            ];
            quad(b.root().slot("trim"), q.map(|p| p + lift), 1.0);
        }
    }
    // Along the top and the bottom, and the rail it slides on.
    for (y, z0, z1, hh) in [
        (2.27, h.b[1] + 0.05, 0.369, 0.009),
        (0.36, h.b[1] + 0.05, 0.369, 0.009),
        (1.30, 0.38, 2.42, 0.03),
    ] {
        let q = [at(z0, y), at(z0, y + hh), at(z1, y + hh), at(z1, y)];
        quad(b.root().slot("trim"), q.map(|p| p + lift), 1.0);
    }
    // The gap between the rear doors.
    let z = |y: f32| {
        let t = ((y - foot(h.back[0])) / (2.40 - foot(h.back[0]))).max(0.0);
        let set = if y < 1.2 {
            s.tail - 0.02
        } else {
            mix(h.back[0], h.back[1], t) + 0.012 * 4.0 * t * (1.0 - t)
        };
        set + 0.006
    };
    let w = 0.005;
    for y in [0.56, 0.80, 1.00, 1.215, 1.55, 1.80, 2.05, 2.30].windows(2) {
        let (a, c) = (y[0], y[1]);
        poly(
            b.root().slot("trim"),
            &[
                v3(-w, a, z(a)),
                v3(w, a, z(a)),
                v3(w, c, z(c)),
                v3(-w, c, z(c)),
            ],
            Vec3::Z,
        );
    }
    // Their handle and hinges.
    cuboid(
        b.root(),
        all("trim"),
        v3(0.13, 1.06, z(1.06) + 0.008),
        v3(0.09, 0.03, 0.012),
    );
    sides(|x| {
        for y in [0.70, 1.42, 2.10] {
            let hinge = if y < 1.2 {
                s.w - 0.115
            } else {
                h.w[0] - 0.115 - 0.08 * (y - 1.2)
            };
            cuboid(
                b.root(),
                all("trim"),
                v3(x * hinge, y, z(y) - 0.02),
                v3(0.045, 0.035, 0.02),
            );
        }
    });
}
