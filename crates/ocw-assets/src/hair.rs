//! The riders' hair on the near model (spec 14 Phase 4, 4N *Hair*; the
//! user, 2026-11-28: "fix also the haircuts, they look unrealistic"):
//! every style one piece, built as the beards are (`crate::faces`) – a
//! thin shell on the scalp that carries the hair's density per vertex, so
//! the hairline, the temples, the sideburns and the nape thin into the
//! skin (`ocw-render`'s `gear.wesl`, `KIND_HAIR`: no transparency) – with
//! the style's volume over the scalp, and what hangs from it (the long
//! hair's curtain, tails, buns, braids, locs) as lofts on it.
//!
//! **The scalp** ([`scalp`]) is a grid of rays from the skull's centre
//! round the crown ([`crown`]: the pole tilted back, where hair grows in
//! a whorl): each vertex lies on the head's skin as drawn – the skull,
//! the sculpted face, the neck, over the ears where the style covers them
//! ([`Head`]) – lifted by the style's thickness; where the hair thins out
//! the shell lies on the skin, one ring further under it. Under a helmet
//! ([`Fit::Helmet`]) the shell is pressed under the inner surface of
//! every helmet's shell, retention band and straps (all four: one piece
//! is worn under each), and below the rim it stands out as far as the
//! rim lets it; bare ([`Fit::Bare`], the character editor's helmet off,
//! Q28) it has its full volume.
//!
//! **Vertex colours** (`COLOR_0`, hair v2): red the density (0 … 1),
//! green a shade of hair and skin under it (1 none: the tie, the hollows
//! of curls), blue the flow coordinate – lines of equal blue are the
//! strands, [`FLOW_SPAN`] metres across – and alpha `1 − texture / 100`
//! ([`Texture`]). The beards keep alpha 1 (the v1 strands).
//!
//! The far model keeps the first generated shapes (`rider::build` at
//! `Detail::Low`: a few dozen triangles a style; the bikes' baked far
//! rider wears the default one). Everything here is a pure function of
//! constants: the same bytes on every machine.

use crate::stable::Stable;
use std::f32::consts::PI;
use std::sync::OnceLock;

use glam::{Quat, Vec3};

use crate::helmet::{self, Helmet};
use crate::mesh::{Parts, Shape, ray_triangle};
use crate::rider::{self, Detail};

/// The flow coordinate's span (m): blue × this (`gear.wesl`
/// `HAIR_FLOW_SPAN`).
pub const FLOW_SPAN: f32 = 0.5;

/// How the strands look (the vertex alpha's code; `gear.wesl`
/// `hair_strand`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Texture {
    Straight = 1,
    Wavy = 2,
    Curly = 3,
    Coily = 4,
    /// Cropped: single short hairs (buzz cut, shaved).
    Cropped = 5,
    Locs = 6,
    /// A plait: the geometry codes its herringbone into the flow.
    Braided = 7,
}

/// The vertex colour of hair (see the module's doc).
pub fn rgba(dense: f32, shade: f32, flow: f32, t: Texture) -> [f32; 4] {
    [
        dense.clamp(0.0, 1.0),
        shade.clamp(0.0, 1.0),
        (flow / FLOW_SPAN).clamp(0.0, 1.0),
        1.0 - t as u32 as f32 / 100.0,
    ]
}

/// Under a helmet or bare.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fit {
    Helmet,
    Bare,
}

/// The hair's pieces, one per style of `ocw_core::character::HAIR_STYLES`
/// (none for *Bald*), in the styles' order.
pub static PIECES: [&str; 28] = [
    rider::opt::HAIR_CAP,
    rider::opt::HAIR_BUZZ,
    rider::opt::HAIR_LONG,
    rider::opt::HAIR_TAIL,
    rider::opt::HAIR_BUN,
    rider::opt::HAIR_SHAVED,
    rider::opt::HAIR_CREW_CUT,
    rider::opt::HAIR_TEXTURED,
    rider::opt::HAIR_SIDE_PART,
    rider::opt::HAIR_CURLS,
    rider::opt::HAIR_AFRO,
    rider::opt::HAIR_PIXIE,
    rider::opt::HAIR_MID,
    rider::opt::HAIR_LONG_CURLY,
    rider::opt::HAIR_TAIL_LOW,
    rider::opt::HAIR_BRAID,
    rider::opt::HAIR_BRAIDS,
    rider::opt::HAIR_BUN_LOW,
    rider::opt::HAIR_LOCS,
    rider::opt::HAIR_ROWS,
    rider::opt::HAIR_FRENCH_BRAID,
    rider::opt::HAIR_BOXER_BRAIDS,
    rider::opt::HAIR_BUN_MESSY,
    rider::opt::HAIR_BUN_BRAIDED,
    rider::opt::HAIR_HALF_UP,
    rider::opt::HAIR_BOB,
    rider::opt::HAIR_BOB_LONG,
    rider::opt::HAIR_LONG_WAVY,
];

/// The piece of hair style `i` (`None`: bald).
pub fn piece(i: u8) -> Option<&'static str> {
    match i {
        5 => None,
        0..5 => Some(PIECES[i as usize]),
        _ => Some(*PIECES.get(i as usize - 1).unwrap_or(&PIECES[0])),
    }
}

/// 0 below 0, 1 above 1, smooth between.
fn smooth(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// A number in 0 … 1 for integer cell `(a, b, c)` (the bumps of curls
/// and tufts; deterministic).
fn hash(a: i32, b: i32, c: i32) -> f32 {
    let mut h = (a as u32).wrapping_mul(0x9E37_79B1)
        ^ (b as u32).wrapping_mul(0x85EB_CA77)
        ^ (c as u32).wrapping_mul(0xC2B2_AE3D);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297A_2D39);
    h ^= h >> 15;
    (h & 0xFFFF) as f32 / 65535.0
}

// ---------------------------------------------------------------------
// Where things are.

/// The head's measures for the hair (m from the skull's centre; x to the
/// side, y up, the face towards −z).
pub mod at {
    /// The crown's pole: tilted back by this (rad) from straight up.
    pub const CROWN_TILT: f32 = 0.35;
    /// Under a helmet the hair stays this far (m) inside every helmet.
    pub const MARGIN: f32 = 0.0025;
    /// How steeply the hair may stand out below a helmet's rim (m out
    /// per m away from where it is pressed).
    pub const RIM_SLOPE: f32 = 0.55;
    /// A thinning shell's bare vertices: over the skin, and one ring
    /// further under it (m).
    pub const BARE_OVER: f32 = 0.00015;
    /// The envelope over each ear that hair covering the ears lies on
    /// (half axes, m; the ear's own are 6.5 × 16 × 9 mm).
    pub const EAR_ENVELOPE: glam::Vec3 = glam::Vec3::new(0.016, 0.028, 0.024);
    pub const UNDER: f32 = 0.0004;
    /// The hairline (the crown frame's polar angle in degrees where the
    /// density is 0, by the azimuth from the back, mirrored): the nape,
    /// behind the ears, over the ears with a margin, the sideburns in
    /// front of them, the temples and the forehead – a natural adult
    /// hairline with a slight recession at the temples.
    pub const HAIRLINE: [(f32, f32); 18] = [
        (0.0, 129.0),
        (35.0, 128.0),
        (58.0, 122.0),
        (70.0, 112.0),
        (78.0, 99.0),
        (84.0, 88.0),
        (90.0, 84.0),
        (99.0, 83.0),
        (103.0, 86.0),
        (106.0, 101.0),
        (110.0, 106.0),
        (113.5, 104.0),
        (117.0, 91.0),
        (124.0, 83.0),
        (132.0, 76.5),
        (145.0, 72.5),
        (162.0, 73.5),
        (180.0, 74.0),
    ];
}

/// An orthonormal frame for a grid of rays: `pole` (polar angle 0) and
/// the azimuth 0 along `back`, +π/2 along `side`.
#[derive(Debug, Clone, Copy)]
pub struct Frame {
    pub pole: Vec3,
    pub back: Vec3,
    pub side: Vec3,
}

impl Frame {
    pub fn dir(&self, th: f32, ph: f32) -> Vec3 {
        (self.pole * ph.cos() + (self.back * th.cos() + self.side * th.sin()) * ph.sin())
            .normalize()
    }

    /// The azimuth (rad, −π … π) and polar angle (rad) of direction `d`.
    pub fn angles(&self, d: Vec3) -> (f32, f32) {
        let ph = d.dot(self.pole).clamp(-1.0, 1.0).acos_st();
        let th = d.dot(self.side).atan2_st(d.dot(self.back));
        (th, ph)
    }
}

/// The crown's frame: the pole tilted back, azimuth 0 at the back, +π/2
/// to the rider's left (+x).
pub fn crown() -> Frame {
    let (s, c) = at::CROWN_TILT.sin_cos();
    Frame {
        pole: Vec3::new(0.0, c, s),
        back: Vec3::new(0.0, -s, c),
        side: Vec3::X,
    }
}

/// The hairline's polar angle (degrees) at azimuth `th` (degrees from
/// the back, either side).
pub fn hairline(th: f32) -> f32 {
    let a = th.abs().min(180.0);
    let t = &at::HAIRLINE;
    for k in 0..t.len() - 1 {
        let (a0, p0) = t[k];
        let (a1, p1) = t[k + 1];
        if a <= a1 {
            let u = ((a - a0) / (a1 - a0)).clamp(0.0, 1.0);
            // Smooth between the points (no kinks at them).
            let u = u * u * (3.0 - 2.0 * u);
            return p0 + (p1 - p0) * u;
        }
    }
    t[t.len() - 1].1
}

/// The natural density at direction `d` (the crown frame's angles):
/// 1 inside the hairline, thinning to 0 at it over `soft` degrees
/// (softer at the front, where the hair is finer).
pub fn natural(th: f32, ph: f32, soft: f32) -> f32 {
    let (thd, phd) = (th.to_degrees(), ph.to_degrees());
    let front = smooth((thd.abs() - 125.0) / 30.0);
    smooth((hairline(thd) - phd) / (soft * (1.0 + 0.4 * front)))
}

// ---------------------------------------------------------------------
// Thinning with age (4N Q36 (c)).

/// How far the hairline goes back when it recedes (degrees of the crown
/// frame's polar angle, by the azimuth from the back, mirrored): nothing
/// at the back, round the ears and at the sideburns; most at the temples,
/// less at the middle of the front – the receded hairline is an M with
/// the forelock forward.
pub const RECEDE: [(f32, f32); 7] = [
    (0.0, 0.0),
    (112.0, 0.0),
    (122.0, 10.0),
    (132.0, 22.0),
    (146.0, 24.0),
    (162.0, 14.0),
    (180.0, 9.0),
];
/// The receded hairline thins out over this (degrees): a band of finer,
/// sparser hair as the natural hairline is.
pub const RECEDE_SOFT: f32 = 9.0;
/// The thinning crown: the whorl's radius (degrees round the crown's
/// pole) and the share of the hair kept at its middle.
pub const CROWN_RADIUS: f32 = 34.0;
pub const CROWN_KEEP: f32 = 0.35;

/// How far the hairline recedes (degrees) at azimuth `thd` (degrees from
/// the back, either side).
pub fn recede_depth(thd: f32) -> f32 {
    let a = thd.abs().min(180.0);
    let t = &RECEDE;
    for k in 0..t.len() - 1 {
        let (a0, d0) = t[k];
        let (a1, d1) = t[k + 1];
        if a <= a1 {
            let u = smooth((a - a0) / (a1 - a0));
            return d0 + (d1 - d0) * u;
        }
    }
    t[t.len() - 1].1
}

/// The share of the hair kept at the crown frame's angles (rad) when the
/// hairline recedes (1 everywhere behind the receded hairline).
pub fn recede_keep(th: f32, ph: f32) -> f32 {
    let (thd, phd) = (th.to_degrees(), ph.to_degrees());
    let depth = recede_depth(thd);
    let line = hairline(thd) - depth;
    let keep = smooth((line - phd) / RECEDE_SOFT);
    1.0 - (1.0 - keep) * smooth(depth / 4.0)
}

/// The share of the hair kept when the crown thins: a whorl round the
/// crown's pole, thinnest in its middle, a little wider to the back and
/// the left (a whorl is not round).
pub fn crown_keep(th: f32, ph: f32) -> f32 {
    let phd = ph.to_degrees();
    let r = CROWN_RADIUS * (1.0 + 0.1 * (th - 0.6).cos());
    CROWN_KEEP + (1.0 - CROWN_KEEP) * smooth(phd / r)
}

/// The thinning rank of a scalp vertex at the crown frame's angles
/// (`TEXCOORD_0`'s `u`, `gear.wesl`): −1 … 0 the share of the hair the
/// receding hairline takes, 0 … 1 the share the thinning crown takes; 0
/// where neither does. The two never meet (the band of hair between them
/// is wider than a cell of the grid), so one number carries both.
pub fn rank(th: f32, ph: f32) -> f32 {
    (1.0 - crown_keep(th, ph)) - (1.0 - recede_keep(th, ph))
}

/// The share of the hair kept at rank `r` with the hairline's thinning
/// `(receding, crown)` (`ocw_core::Hairline::thinning`; the shader's
/// twin).
pub fn kept(r: f32, thinning: (f32, f32)) -> f32 {
    (1.0 - thinning.0 * (-r).max(0.0)) * (1.0 - thinning.1 * r.max(0.0))
}

/// Whether a scalp of texture `t` thins with age: not the afro's coils,
/// the locs or the cornrows (`ocw_core::character::hairline_applies`).
pub fn thins(t: Texture) -> bool {
    !matches!(t, Texture::Coily | Texture::Locs | Texture::Braided)
}

// ---------------------------------------------------------------------
// The head and the helmets as the rays meet them.

/// Triangles binned by their direction from a centre, for rays from it.
struct Bins {
    o: Vec3,
    tris: Vec<[Vec3; 3]>,
    cells: Vec<Vec<u32>>,
}

const BIN_U: usize = 72;
const BIN_V: usize = 36;

impl Bins {
    fn uv(d: Vec3) -> (f32, f32) {
        (d.x.atan2_st(-d.z), d.y.clamp(-1.0, 1.0).asin_st())
    }

    fn cell(u: f32, v: f32) -> (usize, usize) {
        let i = (((u + PI) / (2.0 * PI)) * BIN_U as f32).floor() as i32;
        let j = (((v + PI / 2.0) / PI) * BIN_V as f32).floor() as i32;
        (
            i.rem_euclid(BIN_U as i32) as usize,
            j.clamp(0, BIN_V as i32 - 1) as usize,
        )
    }

    fn new(o: Vec3, tris: Vec<[Vec3; 3]>) -> Self {
        let mut cells = vec![Vec::new(); BIN_U * BIN_V];
        for (k, t) in tris.iter().enumerate() {
            let uv: Vec<(f32, f32)> = t.iter().map(|p| Self::uv((*p - o).normalize())).collect();
            let vmin = uv.iter().map(|p| p.1).fold(f32::MAX, f32::min);
            let vmax = uv.iter().map(|p| p.1).fold(f32::MIN, f32::max);
            let (_, j0) = Self::cell(0.0, vmin);
            let (_, j1) = Self::cell(0.0, vmax);
            // (A long edge bows towards the pole between its ends: two
            // bins of room, and near the poles every column.)
            let (j0, j1) = (j0.saturating_sub(2), (j1 + 2).min(BIN_V - 1));
            let polar = vmax > 0.9 || vmin < -0.9;
            let us: Vec<f32> = uv.iter().map(|p| p.0).collect();
            let umin = us.iter().copied().fold(f32::MAX, f32::min);
            let umax = us.iter().copied().fold(f32::MIN, f32::max);
            let mut columns: Vec<usize> = Vec::new();
            if polar {
                columns.extend(0..BIN_U);
            } else if umax - umin > PI {
                // Across ±π: from the largest negative to the smallest
                // positive the long way round.
                let neg = us
                    .iter()
                    .copied()
                    .filter(|u| *u < 0.0)
                    .fold(f32::MIN, f32::max);
                let pos = us
                    .iter()
                    .copied()
                    .filter(|u| *u >= 0.0)
                    .fold(f32::MAX, f32::min);
                let (a, _) = Self::cell(pos, 0.0);
                let (b, _) = Self::cell(neg, 0.0);
                let mut i = a + BIN_U - 1;
                loop {
                    columns.push(i % BIN_U);
                    if i % BIN_U == (b + 1) % BIN_U {
                        break;
                    }
                    i += 1;
                }
            } else {
                let (a, _) = Self::cell(umin, 0.0);
                let (b, _) = Self::cell(umax, 0.0);
                for i in a as i32 - 1..=b as i32 + 1 {
                    columns.push(i.rem_euclid(BIN_U as i32) as usize);
                }
            }
            for i in columns {
                for j in j0..=j1 {
                    cells[j * BIN_U + i].push(k as u32);
                }
            }
        }
        Self { o, tris, cells }
    }

    fn hits(&self, d: Vec3) -> impl Iterator<Item = f32> + '_ {
        let (u, v) = Self::uv(d);
        let (i, j) = Self::cell(u, v);
        self.cells[j * BIN_U + i]
            .iter()
            .filter_map(move |k| ray_triangle(self.o, d, &self.tris[*k as usize]))
    }

    /// The farthest crossing along `d` (unit) from the centre.
    fn last(&self, d: Vec3) -> Option<f32> {
        self.hits(d)
            .fold(None, |m, k| Some(m.map_or(k, |m: f32| m.max(k))))
    }

    /// The nearest crossing.
    fn first(&self, d: Vec3) -> Option<f32> {
        self.hits(d)
            .fold(None, |m, k| Some(m.map_or(k, |m: f32| m.min(k))))
    }
}

/// The head's skin as the hair lies on it.
pub struct Head {
    pub skull: Vec3,
    /// The skull, the face without its ears, the neck.
    skin: Bins,
    /// The same with the ears.
    ears: Bins,
    /// The neck at its thickest build (the heaviest torso's girth): the
    /// long hair hangs clear of it.
    pub neck_thick: Vec<[Vec3; 3]>,
    thick: Bins,
    /// Every triangle of the head as drawn (the tests).
    pub all: Vec<[Vec3; 3]>,
    /// The head's own (its node's: the skull, the face, the ears – not
    /// the neck, which bends on its own joint).
    pub own: Vec<[Vec3; 3]>,
    /// The rigid skull by itself, for the bare edge of the nape.
    scalp: Bins,
    pub ear_tris: Vec<[Vec3; 3]>,
}

impl Head {
    pub fn get() -> &'static Head {
        static HEAD: OnceLock<Head> = OnceLock::new();
        HEAD.get_or_init(Head::build)
    }

    fn build() -> Head {
        let skull = rider::skull_centre();
        let mut s = Shape::default();
        rider::skull_skin(&mut s, skull, Detail::High);
        let mut tris: Vec<[Vec3; 3]> = s.tris().collect();
        let mut own = tris.clone();
        let scalp = Bins::new(skull, tris.clone());
        let mut n = Shape::default();
        rider::neck_skin(&mut n, Detail::High);
        let neck: Vec<[Vec3; 3]> = n.tris().collect();
        tris.extend(neck.iter().copied());
        // The neck at the heaviest build (rider::girth_of: the neck
        // follows a share of the torso's girth), about its joint.
        let thick = 1.0 + rider::neck::GIRTH_SHARE * (ocw_core::BodyShape::Obese.girth().0 - 1.0);
        let pivot = rider::neck_pivot();
        let neck_thick: Vec<[Vec3; 3]> = neck
            .iter()
            .map(|t| {
                t.map(|p| {
                    let q = p - pivot;
                    pivot + Vec3::new(q.x * thick, q.y, q.z * thick)
                })
            })
            .collect();
        let face = crate::faces::set();
        let (mut ear_tris, mut face_tris) = (Vec::new(), Vec::new());
        let ear = Vec3::from(rider::face::EAR);
        let r = Vec3::from(rider::face::EAR_RADII);
        for (slot, shape) in face.face.shapes() {
            if slot != "skin" {
                continue;
            }
            for t in shape.tris() {
                let c = (t[0] + t[1] + t[2]) / 3.0 - skull;
                let in_ear = [-1.0f32, 1.0].iter().any(|side| {
                    let q = c - Vec3::new(side * ear.x, ear.y, ear.z);
                    (q / (r * 1.6 + Vec3::splat(0.002))).length() < 1.0
                });
                if in_ear {
                    ear_tris.push(t);
                } else {
                    face_tris.push(t);
                }
            }
        }
        tris.extend(face_tris.iter().copied());
        own.extend(face_tris.iter().copied());
        own.extend(ear_tris.iter().copied());
        let mut with_ears = tris.clone();
        with_ears.extend(ear_tris.iter().copied());
        Head {
            skull,
            scalp,
            skin: Bins::new(skull, tris),
            ears: Bins::new(skull, with_ears.clone()),
            thick: Bins::new(skull, neck_thick.clone()),
            neck_thick,
            all: with_ears,
            own,
            ear_tris,
        }
    }

    /// How far the skin reaches along `d` (unit) from the skull's centre
    /// as drawn (`ears`: over the ears).
    pub fn mesh(&self, d: Vec3, ears: bool) -> f32 {
        let b = if ears { &self.ears } else { &self.skin };
        b.last(d).unwrap_or_else(|| self.ellipsoid(d))
    }

    /// Over the ears: a smooth envelope round each ear (hair lying over
    /// it does not follow the ear's folds), along `d` from the skull's
    /// centre.
    pub fn ear_envelope(&self, d: Vec3) -> f32 {
        let ear = Vec3::from(rider::face::EAR);
        let mut best = 0.0f32;
        for side in [-1.0f32, 1.0] {
            let c = Vec3::new(side * ear.x, ear.y, ear.z);
            if let Some(t) = ray_ellipsoid(Vec3::ZERO, d, c, at::EAR_ENVELOPE) {
                best = best.max(t);
            }
        }
        best
    }

    /// The skull as a smooth ellipsoid along `d` (its facets' corners lie
    /// on it).
    pub fn ellipsoid(&self, d: Vec3) -> f32 {
        let r = Vec3::from(rider::SKULL_RADII);
        1.0 / (d / r).length()
    }

    /// How far the skin (without the ears) reaches from `o`, a point in
    /// the head, along `d` (unit): the head as drawn, at least the skull's
    /// ellipsoid.
    pub fn reach(&self, o: Vec3, d: Vec3) -> f32 {
        let drawn = self.skin.tris.iter().filter_map(|t| ray_triangle(o, d, t));
        let r = Vec3::from(rider::SKULL_RADII);
        let round = ray_ellipsoid(o - self.skull, d, Vec3::ZERO, r).unwrap_or(0.0);
        drawn.fold(round, f32::max)
    }

    /// The skin smoothed: the skull's ellipsoid where it is outermost,
    /// the face and the neck as drawn.
    pub fn smooth(&self, d: Vec3, ears: bool) -> f32 {
        let r = self.mesh(d, false).max(self.ellipsoid(d));
        if ears {
            r.max(self.ear_envelope(d)).max(self.mesh(d, true))
        } else {
            r
        }
    }
}

/// Where the ray from `o` along `d` (unit) leaves the ellipsoid of half
/// axes `r` round `c` (its far crossing), if it meets it.
pub fn ray_ellipsoid(o: Vec3, d: Vec3, c: Vec3, r: Vec3) -> Option<f32> {
    let q = (o - c) / r;
    let e = d / r;
    let (a, b, cc) = (e.dot(e), 2.0 * q.dot(e), q.dot(q) - 1.0);
    let disc = b * b - 4.0 * a * cc;
    if disc < 0.0 {
        return None;
    }
    let t = (-b + disc.sqrt()) / (2.0 * a);
    (t > 0.0).then_some(t)
}

/// Every helmet's triangles (shells, retention bands, straps), for rays
/// from the skull's centre and for segments.
pub struct Helmets {
    bins: Bins,
    /// The triangles in cells of [`Helmets::CELL`] (segment queries).
    grid: std::collections::HashMap<(i32, i32, i32), Vec<u32>>,
}

impl Helmets {
    const CELL: f32 = 0.02;

    pub fn get() -> &'static Helmets {
        static H: OnceLock<Helmets> = OnceLock::new();
        H.get_or_init(|| {
            let skull = rider::skull_centre();
            let mut tris = Vec::new();
            for h in Helmet::ALL {
                let mut p = Parts::new();
                helmet::build(&mut p, h, skull, Detail::High);
                for (_, s) in p.shapes() {
                    tris.extend(s.tris());
                }
            }
            Helmets::new(skull, tris)
        })
    }

    fn new(o: Vec3, tris: Vec<[Vec3; 3]>) -> Self {
        let mut grid: std::collections::HashMap<(i32, i32, i32), Vec<u32>> =
            std::collections::HashMap::new();
        for (k, t) in tris.iter().enumerate() {
            let lo = t[0].min(t[1]).min(t[2]);
            let hi = t[0].max(t[1]).max(t[2]);
            let c = |v: f32| (v / Self::CELL).floor() as i32;
            for x in c(lo.x)..=c(hi.x) {
                for y in c(lo.y)..=c(hi.y) {
                    for z in c(lo.z)..=c(hi.z) {
                        grid.entry((x, y, z)).or_default().push(k as u32);
                    }
                }
            }
        }
        Self {
            bins: Bins::new(o, tris),
            grid,
        }
    }

    /// The nearest helmet along `d` from the skull's centre.
    fn first(&self, d: Vec3) -> Option<f32> {
        self.bins.first(d)
    }

    /// Whether segment `a` → `b` crosses a helmet's triangle.
    pub fn crossed(&self, a: Vec3, b: Vec3) -> bool {
        let lo = a.min(b);
        let hi = a.max(b);
        let c = |v: f32| (v / Self::CELL).floor() as i32;
        let d = b - a;
        let len = d.length();
        if len < 1e-9 {
            return false;
        }
        let dir = d / len;
        for x in c(lo.x)..=c(hi.x) {
            for y in c(lo.y)..=c(hi.y) {
                for z in c(lo.z)..=c(hi.z) {
                    let Some(ks) = self.grid.get(&(x, y, z)) else {
                        continue;
                    };
                    for k in ks {
                        let t = &self.bins.tris[*k as usize];
                        if let Some(s) = ray_triangle(a, dir, t)
                            && s > 1e-5
                            && s < len - 1e-5
                        {
                            return true;
                        }
                    }
                }
            }
        }
        false
    }
}

// ---------------------------------------------------------------------
// Building blocks.

/// One vertex of a style's scalp: its density, lift over the skin (m),
/// shade, flow coordinate (m).
#[derive(Debug, Clone, Copy)]
pub struct V {
    pub dense: f32,
    pub lift: f32,
    pub shade: f32,
    pub flow: f32,
}

/// Where a scalp vertex is: its direction from the skull's centre and the
/// crown frame's azimuth (rad, from the back, + the rider's left) and
/// polar angle (rad).
#[derive(Debug, Clone, Copy)]
pub struct At {
    pub d: Vec3,
    pub th: f32,
    pub ph: f32,
}

/// The default grid: the crown frame's azimuths (degrees from the back,
/// mirrored) – finer at the sides, where the hairline turns round the
/// ears and the sideburns – and polar angles (degrees).
const COLS: [f32; 14] = [
    0.0, 30.0, 56.0, 73.0, 84.0, 94.0, 102.0, 107.0, 112.0, 117.0, 126.0, 140.0, 158.0, 180.0,
];
const ROWS: [f32; 16] = [
    0.0, 12.0, 26.0, 40.0, 53.0, 63.0, 71.0, 79.0, 87.0, 95.0, 102.0, 109.0, 116.0, 123.0, 130.0,
    137.0,
];

/// The full circle of columns (rad, ascending) from the mirrored half
/// `half` (degrees, 0 … 180) and `extra` (degrees, signed).
fn columns(half: &[f32], extra: &[f32]) -> Vec<f32> {
    let mut c: Vec<f32> = half
        .iter()
        .flat_map(|a| [*a, -*a])
        .chain(extra.iter().copied())
        .filter(|a| *a > -180.0 + 1e-3)
        .collect();
    c.sort_by(f32::total_cmp);
    c.dedup_by(|a, b| (*a - *b).abs() < 0.5);
    c.into_iter().map(f32::to_radians).collect()
}

/// A grid of vertices (`nx × ny`, row-major; `wrap`: the last column
/// joins the first; `pole`: row 0 is one point), emitted as triangles
/// facing `out(position)`; `keep(i, j)` says which cells are drawn.
struct Grid {
    nx: usize,
    ny: usize,
    wrap: bool,
    pole: bool,
    pos: Vec<Vec3>,
    col: Vec<[f32; 4]>,
    /// The thinning rank per vertex ([`rank`]; empty: none).
    uv: Vec<[f32; 2]>,
}

impl Grid {
    fn emit(&self, s: &mut Shape, keep: impl Fn(usize, usize) -> bool, out: impl Fn(Vec3) -> Vec3) {
        let (nx, ny) = (self.nx, self.ny);
        let id = |i: usize, j: usize| if self.pole && j == 0 { 0 } else { j * nx + i };
        let mut index = vec![u32::MAX; nx * ny];
        let (mut verts, mut colours, mut tris) = (Vec::new(), Vec::new(), Vec::new());
        let mut uvs = Vec::new();
        let cols = if self.wrap { nx } else { nx - 1 };
        for j in 0..ny - 1 {
            for i in 0..cols {
                if !keep(i, j) {
                    continue;
                }
                let i1 = (i + 1) % nx;
                let mut v = [0u32; 4];
                for (k, (ii, jj)) in [(i, j), (i1, j), (i, j + 1), (i1, j + 1)]
                    .into_iter()
                    .enumerate()
                {
                    let n = id(ii, jj);
                    if index[n] == u32::MAX {
                        index[n] = verts.len() as u32;
                        verts.push(self.pos[n]);
                        colours.push(self.col[n]);
                        uvs.push(self.uv.get(n).copied().unwrap_or([0.0; 2]));
                    }
                    v[k] = index[n];
                }
                // Mirrored diagonals either side of the middle (a mirrored
                // style is mirrored triangle for triangle).
                let cells = if 2 * i >= cols {
                    [[v[0], v[1], v[3]], [v[0], v[3], v[2]]]
                } else {
                    [[v[0], v[1], v[2]], [v[1], v[3], v[2]]]
                };
                for mut t in cells {
                    let [a, b, c] = t.map(|k| verts[k as usize]);
                    let n = (b - a).cross(c - a);
                    if n.length() < 1e-10 || t[0] == t[1] || t[1] == t[2] || t[0] == t[2] {
                        continue;
                    }
                    if n.dot(out((a + b + c) / 3.0)) < 0.0 {
                        t.swap(1, 2);
                    }
                    tris.push(t);
                }
            }
        }
        let from = s.positions.len();
        add(s, &verts, &tris, &colours);
        if !self.uv.is_empty() {
            s.uv_from(from, |k| uvs[k]);
        }
    }
}

/// A triangle turned by [`orient`] must face its way by at least this
/// (the cosine between its normal and the wanted direction): a decision
/// that close to a tie could go either way with another platform's
/// sin / cos, and the files would differ between machines.
const ORIENT_MARGIN: f32 = 0.2;

/// Turns each of `tris` (over `verts`) to face `wants[k]`; returns the
/// smallest |cosine| between a triangle's normal and its wanted
/// direction (how clear-cut the decisions were).
fn orient(tris: &mut [[u32; 3]], verts: &[Vec3], wants: &[Vec3]) -> f32 {
    let mut margin = f32::MAX;
    for (t, want) in tris.iter_mut().zip(wants) {
        let [a, b, c] = t.map(|k| verts[k as usize]);
        let nn = (b - a).cross(c - a).normalize_or_zero();
        let cos = nn.dot(want.normalize_or_zero());
        margin = margin.min(cos.abs());
        if cos < 0.0 {
            t.swap(1, 2);
        }
    }
    margin
}

/// Adds `tris` over `verts` with smooth normals (by angle, as Blender
/// computes them) and the vertex colours.
fn add(s: &mut Shape, verts: &[Vec3], tris: &[[u32; 3]], colours: &[[f32; 4]]) {
    let from = s.positions.len();
    let mut part = Shape::default();
    part.add_smooth(verts, tris);
    part.smooth_by_angle();
    let base = from as u32;
    s.positions.extend(part.positions);
    s.normals.extend(part.normals);
    s.indices.extend(part.indices.into_iter().map(|i| base + i));
    s.colour_from(from, |k| colours[k]);
}

/// A scalp: the grid of `frame` with columns `cols`, rows `rows` (rad),
/// `ears`: lying over the ears; `style` gives each vertex its hair.
struct Scalp<'a> {
    frame: Frame,
    cols: Vec<f32>,
    rows: Vec<f32>,
    ears: bool,
    /// The last column joins the first.
    wrap: bool,
    texture: Texture,
    fit: Fit,
    style: &'a dyn Fn(At) -> V,
}

fn scalp(s: &mut Shape, sc: &Scalp) {
    let head = Head::get();
    let skull = head.skull;
    let crown = crown();
    let (nx, ny) = (sc.cols.len(), sc.rows.len());
    let pole = sc.rows[0] == 0.0;
    let n = nx * ny;
    let mut d = vec![Vec3::ZERO; n];
    let mut angles = vec![(0.0f32, 0.0f32); n];
    let mut v = vec![
        V {
            dense: 0.0,
            lift: 0.0,
            shade: 1.0,
            flow: 0.0,
        };
        n
    ];
    for j in 0..ny {
        for i in 0..nx {
            let k = j * nx + i;
            let dir = sc.frame.dir(sc.cols[i], sc.rows[j]);
            let (th, ph) = crown.angles(dir);
            d[k] = dir;
            angles[k] = (th, ph);
            v[k] = (sc.style)(At { d: dir, th, ph });
            if v[k].dense < 0.02 {
                v[k].dense = 0.0;
            }
        }
    }
    // Which vertices are next to hair (their cells are drawn).
    let dense_at = |i: usize, j: usize| v[j * nx + i].dense > 0.0;
    let near_at = |i: usize, j: usize| {
        let mut any = false;
        for dj in -1i32..=1 {
            let jj = j as i32 + dj;
            if jj < 0 || jj >= ny as i32 {
                continue;
            }
            for di in -1i32..=1 {
                let ii = i as i32 + di;
                let ii = if sc.wrap {
                    ii.rem_euclid(nx as i32)
                } else if ii < 0 || ii >= nx as i32 {
                    continue;
                } else {
                    ii
                };
                any |= dense_at(ii as usize, jj as usize);
            }
        }
        any
    };
    let near_v: Vec<bool> = (0..n).map(|k| near_at(k % nx, k / nx)).collect();
    let near = |i: usize, j: usize| near_v[j * nx + i];
    let mut r = vec![0.0f32; n];
    let mut base = vec![0.0f32; n];
    let mut meshes = vec![0.0f32; n];
    for j in 0..ny {
        for i in 0..nx {
            let k = j * nx + i;
            let mesh = head.mesh(d[k], sc.ears);
            meshes[k] = mesh;
            let smooth_r = head.smooth(d[k], sc.ears);
            let dense = v[k].dense;
            let mut b = mesh + (smooth_r - mesh).max(0.0) * smooth(dense * 3.0);
            // Where the hair is, over the neck of the heaviest build too
            // (the nape: a thinner neck has the hair a little thicker).
            if let Some(t) = head.thick.last(d[k]) {
                b += ((t + at::BARE_OVER) - b).max(0.0) * smooth(dense * 2.5);
            }
            base[k] = b;
            r[k] = if dense > 0.0 {
                b + at::BARE_OVER + (v[k].lift - at::BARE_OVER).max(0.0) * smooth(dense * 2.5)
            } else if d[k].z > 0.0 && d[k].y * (mesh + at::BARE_OVER) < -0.07 {
                // A zero-density vertex still draws skin. The nape
                // moves with the head, so its bare edge must close
                // inside the skull even on a narrow or turning neck.
                head.scalp.last(d[k]).expect("the skull") - at::UNDER
            } else if near(i, j) {
                mesh + at::BARE_OVER
            } else {
                mesh - at::UNDER
            };
        }
    }
    if sc.fit == Fit::Helmet {
        let origins = vec![skull; n];
        let helmets = Helmets::get();
        let flat = press(
            &mut r,
            &base,
            &d,
            &origins,
            |k| v[k].dense > 0.0,
            |k| helmets.first(d[k]),
            |k| {
                let (i, j) = (k % nx, k / nx);
                let mut out = Vec::new();
                for (di, dj) in [
                    (-1i32, 0i32),
                    (1, 0),
                    (0, -1),
                    (0, 1),
                    (1, 1),
                    (-1, -1),
                    (1, -1),
                    (-1, 1),
                ] {
                    let jj = j as i32 + dj;
                    if jj < 0 || jj >= ny as i32 {
                        continue;
                    }
                    let ii = i as i32 + di;
                    if !sc.wrap && (ii < 0 || ii >= nx as i32) {
                        continue;
                    }
                    let ii = ii.rem_euclid(nx as i32);
                    out.push(jj as usize * nx + ii as usize);
                }
                out
            },
        );
        for k in 0..n {
            if flat[k] {
                v[k].dense = 0.0;
                r[k] = meshes[k] + at::BARE_OVER;
            }
        }
        // A part that dips into the skin crosses even the bare shell
        // there: no hair at either end of such an edge.
        for _ in 0..6 {
            let mut any = false;
            for k in 0..n {
                let (i, j) = (k % nx, k / nx);
                for (di, dj) in [(1i32, 0i32), (0, 1), (1, 1), (1, -1)] {
                    let jj = j as i32 + dj;
                    let ii = i as i32 + di;
                    if jj < 0 || jj >= ny as i32 || (!sc.wrap && ii >= nx as i32) {
                        continue;
                    }
                    let u = jj as usize * nx + ii.rem_euclid(nx as i32) as usize;
                    if (v[k].dense > 0.0 || v[u].dense > 0.0)
                        && helmets.crossed(skull + d[k] * r[k], skull + d[u] * r[u])
                    {
                        for x in [k, u] {
                            v[x].dense = 0.0;
                            r[x] = meshes[x] + at::BARE_OVER;
                        }
                        any = true;
                    }
                }
            }
            if !any {
                break;
            }
        }
    }
    let pos: Vec<Vec3> = (0..n).map(|k| skull + d[k] * r[k]).collect();
    let col: Vec<[f32; 4]> = (0..n)
        .map(|k| {
            let x = v[k];
            if x.dense > 0.0 {
                rgba(x.dense, x.shade, x.flow, sc.texture)
            } else {
                rgba(0.0, 1.0, x.flow, sc.texture)
            }
        })
        .collect();
    // The thinning rank (4N Q36): every scalp carries it, zero where
    // the style does not thin ([`thins`]).
    let uv: Vec<[f32; 2]> = (0..n)
        .map(|k| {
            let (th, ph) = angles[k];
            [if thins(sc.texture) { rank(th, ph) } else { 0.0 }, 0.0]
        })
        .collect();
    let grid = Grid {
        nx,
        ny,
        wrap: sc.wrap,
        pole,
        pos,
        col,
        uv,
    };
    let first = s.positions.len();
    grid.emit(
        s,
        |i, j| {
            [(0, 0), (1, 0), (0, 1), (1, 1)].iter().any(|(di, dj)| {
                near(
                    (i + di).min(if sc.wrap { nx } else { nx - 1 }) % nx,
                    (j + dj).min(ny - 1),
                )
            })
        },
        |p| (p - skull).normalize(),
    );
    // Where the hair has thinned away, the shader draws skin. Match
    // the normal of the underlying head across the hairline too.
    for i in first..s.positions.len() {
        let q = s.positions[i] - skull;
        let hair = smooth(s.colors[i][0] / 0.6);
        s.normals[i] = rider::skull_normal(q)
            .lerp(s.normals[i], hair)
            .normalize_or(s.normals[i]);
    }
}

/// Presses a grid of rays under every helmet: each reach `r[k]` (along
/// `d[k]` from `o`) stays [`at::MARGIN`] inside the nearest helmet along
/// its ray, and where the ray passes below a rim it rises from the pressed
/// neighbours at most [`at::RIM_SLOPE`]; never below `base[k]` plus a
/// millimetre where the hair is (`hair(k)`). Then every edge (to the
/// `neighbours`) that still crosses a helmet is lowered towards the skin.
#[allow(clippy::too_many_arguments)]
fn press(
    r: &mut [f32],
    base: &[f32],
    d: &[Vec3],
    o: &[Vec3],
    hair: impl Fn(usize) -> bool,
    first: impl Fn(usize) -> Option<f32>,
    neighbours: impl Fn(usize) -> Vec<usize>,
) -> Vec<bool> {
    let helmets = Helmets::get();
    let n = r.len();
    let hit: Vec<f32> = (0..n)
        .map(|k| first(k).map_or(f32::MAX, |h| h - at::MARGIN))
        .collect();
    // How high the hair may stand: the nearest pressed point plus the
    // slope over the way to it (all pairs; a few hundred rays).
    let cap: Vec<f32> = (0..n)
        .map(|k| {
            let p = o[k] + d[k] * r[k];
            (0..n)
                .filter(|u| hit[*u] < f32::MAX)
                .map(|u| hit[u] + at::RIM_SLOPE * p.distance(o[u] + d[u] * hit[u]))
                .fold(f32::MAX, f32::min)
        })
        .collect();
    for k in 0..n {
        let top = cap[k].min(hit[k]);
        if r[k] > top {
            let floor = if hair(k) {
                base[k] + at::BARE_OVER
            } else {
                r[k].min(base[k])
            };
            r[k] = top.max(floor.min(r[k]));
        }
    }
    let mut flat = vec![false; n];
    for round in 0..17 {
        let mut lower = vec![false; n];
        for k in 0..n {
            for u in neighbours(k) {
                if helmets.crossed(o[k] + d[k] * r[k], o[u] + d[u] * r[u]) {
                    lower[k] = true;
                    lower[u] = true;
                }
            }
        }
        if !lower.iter().any(|x| *x) {
            break;
        }
        if round == 16 {
            // Pressed flat to the skin and still crossed (a helmet's rim
            // dipping to the skin): no hair there.
            flat = lower;
            break;
        }
        for k in 0..n {
            if lower[k] {
                let floor = (base[k] + at::BARE_OVER).min(r[k]);
                r[k] = floor + (r[k] - floor) * 0.6;
            }
        }
    }
    flat
}

/// The point `out` (m) over the head's skin in direction `dir` from the
/// skull's centre.
fn on_head(dir: Vec3, out: f32) -> Vec3 {
    let head = Head::get();
    let d = dir.normalize();
    head.skull + d * (head.smooth(d, false) + out)
}

/// A lock of hair along `path` (a tail, a braid, a loc): rings of
/// `sides` round it, radii `radii`, closed at the end in a point; the
/// flow runs along it (`twist`: m of flow per m along – a plait's or a
/// rope's diagonal strands), `lobes`: (period m, depth 0 … 1) of a
/// braid's bulges; `shade(t)` the shade along (0 … 1).
#[allow(clippy::too_many_arguments)]
fn lock(
    s: &mut Shape,
    path: &[Vec3],
    radii: &[f32],
    sides: usize,
    texture: Texture,
    twist: f32,
    lobes: Option<(f32, f32)>,
    shade: impl Fn(f32) -> f32,
) {
    let m = path.len();
    // Parallel-transported frames.
    let mut tangent: Vec<Vec3> = (0..m)
        .map(|k| {
            let a = path[k.saturating_sub(1)];
            let b = path[(k + 1).min(m - 1)];
            (b - a).normalize()
        })
        .collect();
    tangent[0] = (path[1] - path[0]).normalize();
    let mut normal = vec![Vec3::ZERO; m];
    normal[0] = {
        let x = Vec3::X - tangent[0] * tangent[0].dot(Vec3::X);
        if x.length() > 1e-3 {
            x.normalize()
        } else {
            tangent[0].any_orthonormal_vector()
        }
    };
    for k in 1..m {
        let q = Quat::from_rotation_arc(tangent[k - 1], tangent[k]);
        let nn = q * normal[k - 1];
        normal[k] = (nn - tangent[k] * tangent[k].dot(nn)).normalize();
    }
    let mut along = vec![0.0f32; m];
    for k in 1..m {
        along[k] = along[k - 1] + path[k].distance(path[k - 1]);
    }
    let total = along[m - 1].max(1e-6);
    let mut verts = Vec::new();
    let mut colours = Vec::new();
    for k in 0..m - 1 {
        let b = tangent[k].cross(normal[k]);
        let (lobe, lshade) = match lobes {
            Some((period, depth)) => {
                let w = (along[k] / period * 2.0 * PI).cos();
                (1.0 + depth * w, 0.82 + 0.18 * w)
            }
            None => (1.0, 1.0),
        };
        for i in 0..sides {
            let u = i as f32 / sides as f32 * 2.0 * PI;
            let e = normal[k] * u.cos() + b * u.sin();
            verts.push(path[k] + e * radii[k] * lobe);
            // Folded round the lock: no seam in the flow.
            let around = (if u > PI { 2.0 * PI - u } else { u }) * radii[k];
            colours.push(rgba(
                1.0,
                shade(along[k] / total) * lshade,
                0.02 + around + twist * along[k],
                texture,
            ));
        }
    }
    let tip = verts.len() as u32;
    verts.push(path[m - 1]);
    colours.push(rgba(1.0, shade(1.0), 0.02 + twist * along[m - 1], texture));
    // The start closed too (it lies in the scalp or a tie).
    let root = verts.len() as u32;
    verts.push(path[0] - tangent[0] * radii[0] * 0.4);
    colours.push(rgba(1.0, shade(0.0) * 0.8, 0.02, texture));
    let mut tris = Vec::new();
    for i in 0..sides as u32 {
        tris.push([root, (i + 1) % sides as u32, i]);
    }
    for k in 0..m - 2 {
        for i in 0..sides {
            let a = (k * sides + i) as u32;
            let b = (k * sides + (i + 1) % sides) as u32;
            let c = a + sides as u32;
            let dd = b + sides as u32;
            tris.push([a, c, b]);
            tris.push([b, c, dd]);
        }
    }
    let last = ((m - 2) * sides) as u32;
    for i in 0..sides as u32 {
        tris.push([last + i, tip, last + (i + 1) % sides as u32]);
    }
    // Outward: each face away from the path's point nearest to it.
    for t in &mut tris {
        let [a, b, c] = t.map(|k| verts[k as usize]);
        let at = (a + b + c) / 3.0;
        let near = path
            .iter()
            .copied()
            .min_by(|p, q| p.distance(at).total_cmp(&q.distance(at)))
            .unwrap_or(path[0]);
        let away = if at.distance(near) < 1e-6 {
            tangent[0]
        } else {
            at - near
        };
        if (b - a).cross(c - a).dot(away) < 0.0 {
            t.swap(1, 2);
        }
    }
    add(s, &verts, &tris, &colours);
}

/// A hair tie round `at` across `axis`: a thin dark band.
fn tie(s: &mut Shape, at: Vec3, axis: Vec3, r: f32) {
    let a = axis.normalize();
    let e0 = {
        let x = Vec3::X - a * a.dot(Vec3::X);
        if x.length() > 1e-3 {
            x.normalize()
        } else {
            a.any_orthonormal_vector()
        }
    };
    const SEG: usize = 7;
    const SIDES: usize = 3;
    let mut verts = Vec::new();
    let mut colours = Vec::new();
    for i in 0..SEG {
        let ang = i as f32 / SEG as f32 * 2.0 * PI;
        let e = Quat::from_axis_angle(a, ang) * e0;
        for k in 0..SIDES {
            let v = k as f32 / SIDES as f32 * 2.0 * PI;
            verts.push(at + e * (r + 0.0028 * v.cos()) + a * 0.0028 * v.sin());
            let g = 0.78 + 0.22 * v.sin().max(0.0);
            colours.push([g, g, g, 1.0]);
        }
    }
    let mut tris = Vec::new();
    for i in 0..SEG {
        for k in 0..SIDES {
            let a0 = (i * SIDES + k) as u32;
            let a1 = (i * SIDES + (k + 1) % SIDES) as u32;
            let b0 = (((i + 1) % SEG) * SIDES + k) as u32;
            let b1 = (((i + 1) % SEG) * SIDES + (k + 1) % SIDES) as u32;
            tris.push([a0, b0, a1]);
            tris.push([a1, b0, b1]);
        }
    }
    // Outward from the band's circle.
    let [p, q, w] = tris[0].map(|k| verts[k as usize]);
    let c = (p + q + w) / 3.0;
    let ring = at + (c - at - a * a.dot(c - at)).normalize() * r;
    if (q - p).cross(w - p).dot(c - ring) < 0.0 {
        for t in &mut tris {
            t.swap(1, 2);
        }
    }
    let from = s.positions.len();
    add(s, &verts, &tris, &colours);
    // (Texture coordinates of its own, zero: a file's primitive without
    // them comes back from Blender with them, 15F.)
    s.uv_from(from, |_| [0.0, 0.0]);
}

// ---------------------------------------------------------------------
// Flow coordinates (m across the strands).

/// Radiating from the crown's whorl.
fn flow_crown(a: At) -> f32 {
    a.th.abs() * 0.08
}

/// Falling straight down from the top (meridians round the vertical).
fn flow_fall(d: Vec3) -> f32 {
    d.x.atan2_st(d.z).abs() * 0.09
}

/// Combed towards `tie` (from the skull's centre): the great circles
/// through it, folded at the middle.
fn flow_to(d: Vec3, tie: Vec3) -> f32 {
    let a = tie.normalize();
    let e1 = (Vec3::Y - a * a.y).normalize();
    let e2 = a.cross(e1);
    d.dot(e2).atan2_st(d.dot(e1)).abs() * 0.09
}

// ---------------------------------------------------------------------
// The styles.

/// Lift profile helpers on the crown frame (degrees).
fn top(a: At) -> f32 {
    1.0 - smooth((a.ph.to_degrees() - 30.0) / 60.0)
}

fn front(a: At) -> f32 {
    smooth((a.th.to_degrees().abs() - 120.0) / 45.0)
}

/// A value-noise bump on the crown frame: cells of `size` degrees.
fn bumps(a: At, size: f32, seed: i32) -> f32 {
    let x = a.th.to_degrees().abs() * a.ph.sin().max(0.2) / size;
    let y = a.ph.to_degrees() / size;
    let (i, j) = (x.floor(), y.floor());
    let (fx, fy) = (x - i, y - j);
    let h = |di: f32, dj: f32| hash((i + di) as i32, (j + dj) as i32, seed);
    let sx = fx * fx * (3.0 - 2.0 * fx);
    let sy = fy * fy * (3.0 - 2.0 * fy);
    let a0 = h(0.0, 0.0) + (h(1.0, 0.0) - h(0.0, 0.0)) * sx;
    let a1 = h(0.0, 1.0) + (h(1.0, 1.0) - h(0.0, 1.0)) * sx;
    a0 + (a1 - a0) * sy
}

/// The default scalp of `fit` for a style function.
fn plain<'a>(fit: Fit, texture: Texture, style: &'a dyn Fn(At) -> V) -> Scalp<'a> {
    Scalp {
        frame: crown(),
        cols: columns(&COLS, &[]),
        rows: ROWS.iter().map(|r| r.to_radians()).collect(),
        ears: false,
        wrap: true,
        texture,
        fit,
        style,
    }
}

/// The scalp of a cropped style: a millimetre or two over the skin, so
/// finer at the back (longer edges would cut under the skull's curve).
fn close<'a>(fit: Fit, style: &'a dyn Fn(At) -> V) -> Scalp<'a> {
    Scalp {
        cols: columns(&COLS, &[15.0, 43.0, -15.0, -43.0]),
        ..plain(fit, Texture::Cropped, style)
    }
}

fn bare(fit: Fit, k: f32) -> f32 {
    if fit == Fit::Bare { k } else { 1.0 }
}

/// A close cut ends on the head. Otherwise the last dense row sits
/// over the widest neck and travels out with the head on a turn. Fade
/// one grid row sooner at the back, leaving the ears and temples alone.
fn close_cut(a: At, soft: f32) -> f32 {
    let nape = 1.0 - smooth((a.th.to_degrees().abs() - 26.0) / 38.0);
    natural(a.th, a.ph + 7f32.to_radians() * nape, soft)
}

/// Short (the default): about a centimetre on top, shorter at the sides
/// and the nape, a natural hairline, combed from the crown.
fn short(s: &mut Shape, fit: Fit) {
    let k = bare(fit, 1.3);
    let style = move |a: At| V {
        // Several locks taper towards the temples and nape. Spread
        // their transition over more than one 7–8 degree grid row.
        dense: close_cut(a, 10.0 - 4.0 * front(a)),
        lift: (0.0035 + 0.0065 * top(a) + 0.002 * front(a) * top(a)) * k,
        shade: 1.0,
        flow: flow_crown(a),
    };
    scalp(s, &plain(fit, Texture::Straight, &style));
}

/// Buzz cut: two millimetres all over, the scalp showing through.
fn buzz(s: &mut Shape, fit: Fit) {
    let style = |a: At| V {
        dense: 0.88 * close_cut(a, 10.0 - 3.5 * front(a)),
        lift: 0.0022,
        shade: 1.0,
        flow: flow_crown(a),
    };
    scalp(s, &close(fit, &style));
}

/// Shaved: a day's regrowth, a shadow on the skin.
fn shaved(s: &mut Shape, fit: Fit) {
    let style = |a: At| V {
        dense: 0.5 * natural(a.th, a.ph, 6.0),
        lift: 0.0013,
        shade: 1.0,
        flow: flow_crown(a),
    };
    scalp(s, &close(fit, &style));
}

/// Crew cut: tapered short at the sides and the nape, longer on top and
/// at the front.
fn crew_cut(s: &mut Shape, fit: Fit) {
    let k = bare(fit, 1.15);
    let style = move |a: At| V {
        dense: natural(a.th, a.ph, 6.0) * (0.92 + 0.08 * top(a)),
        // (Thinner, the edges between the nape's columns cut the skull.)
        lift: (0.0021 + 0.0052 * top(a) + 0.002 * front(a) * top(a)) * k,
        shade: 1.0,
        flow: flow_crown(a),
    };
    scalp(s, &plain(fit, Texture::Straight, &style));
}

/// Short textured: tufts on top, short sides.
fn textured(s: &mut Shape, fit: Fit) {
    let k = bare(fit, 1.35);
    let style = move |a: At| {
        let t = top(a);
        V {
            dense: natural(a.th, a.ph, 5.5),
            lift: (0.003 + 0.009 * t + 0.007 * t * bumps(a, 13.0, 3)) * k,
            shade: 0.86 + 0.14 * bumps(a, 13.0, 3),
            flow: flow_crown(a),
        }
    };
    scalp(s, &plain(fit, Texture::Straight, &style));
}

/// The side part's line (the crown frame's azimuth, degrees: on the
/// rider's left, a hand's breadth from the middle).
const PART: f32 = 150.0;

/// Side part: parted on the left, the long side swept over the top to
/// the right, short at the sides and the nape.
fn side_part(s: &mut Shape, fit: Fit) {
    let k = bare(fit, 1.3);
    let style = move |a: At| {
        let thd = a.th.to_degrees();
        let phd = a.ph.to_degrees();
        // The parting: a line of skin from the hairline to the crown.
        let off = (thd - PART).abs();
        let part = (1.0 - smooth(off / 4.0)) * smooth((phd - 18.0) / 10.0);
        // Swept across the top from the part; falling at the sides.
        let across = smooth((thd.abs() - 105.0) / 35.0) * (1.0 - smooth((phd - 80.0) / 20.0));
        let flow = flow_crown(a) * (1.0 - across) + a.ph * 0.09 * across;
        // The long side has more volume, rising from the part.
        let long = if thd < PART { 0.003 * top(a) } else { 0.0 };
        V {
            dense: natural(a.th, a.ph, 5.5) * (1.0 - 0.45 * part),
            lift: ((0.0035 + 0.0065 * top(a) + long + 0.002 * front(a)) * (1.0 - 0.75 * part)) * k,
            shade: 1.0 - 0.3 * part,
            flow,
        }
    };
    let sc = Scalp {
        cols: columns(&COLS, &[PART - 4.0, PART, PART + 4.0]),
        ..plain(fit, Texture::Straight, &style)
    };
    scalp(s, &sc);
}

/// Short curly: a close layer of curls.
fn curls(s: &mut Shape, fit: Fit) {
    let k = bare(fit, 1.25);
    let style = move |a: At| {
        let b = bumps(a, 9.0, 7);
        V {
            dense: natural(a.th, a.ph, 6.0),
            lift: (0.008 + 0.008 * top(a) + 0.005 * b) * k,
            shade: 0.72 + 0.28 * b,
            flow: flow_crown(a),
        }
    };
    scalp(s, &plain(fit, Texture::Curly, &style));
}

/// Afro: a round volume of coils; under a helmet pressed flat on top and
/// standing out below the rim.
fn afro(s: &mut Shape, fit: Fit) {
    let head = Head::get();
    let style = move |a: At| {
        let b = bumps(a, 9.0, 11);
        // The outline: a sphere a little above and behind the skull's
        // centre.
        let c = Vec3::new(0.0, 0.02, 0.016);
        let rad = Vec3::new(0.125, 0.128, 0.132);
        // Where the ray from the skull's centre leaves it.
        let dir = a.d;
        let q = dir / rad;
        let w = c / rad;
        let (aa, bb, cc) = (q.dot(q), 2.0 * q.dot(-w), w.dot(w) - 1.0);
        let t = (-bb + (bb * bb - 4.0 * aa * cc).max(0.0).sqrt()) / (2.0 * aa);
        let skin = head.smooth(dir, false);
        let dense = natural(a.th, a.ph, 5.0);
        V {
            dense,
            lift: ((t - skin).max(0.012) + 0.009 * b) * smooth(dense * 1.4),
            shade: 0.7 + 0.3 * b,
            flow: flow_crown(a),
        }
    };
    scalp(s, &plain(fit, Texture::Coily, &style));
}

/// Pixie: short at the nape and the sides, longer on top with a fringe
/// swept onto the forehead.
fn pixie(s: &mut Shape, fit: Fit) {
    let k = bare(fit, 1.25);
    let style = move |a: At| {
        let thd = a.th.to_degrees();
        let phd = a.ph.to_degrees();
        // The fringe lies on the forehead below the hairline, longer to
        // the right.
        let fringe = smooth((thd.abs() - 140.0) / 18.0)
            * (1.0
                - smooth((phd - hairline(thd) - 6.0 - 6.0 * smooth((-thd - 140.0) / 30.0)) / 6.0));
        let dense = natural(a.th, a.ph, 5.5).max(fringe);
        // (4S F4: tapered close at the sides and the nape, textured
        // and fuller on top, so it reads as a pixie and not a bowl.)
        let b = bumps(a, 12.0, 17);
        let t = top(a);
        V {
            dense,
            lift: (0.0021 + 0.009 * t * t + 0.004 * t * b + 0.004 * front(a) * t)
                * k
                * (1.0 - 0.5 * (1.0 - natural(a.th, a.ph, 5.5)) * fringe),
            shade: 0.86 + 0.14 * b,
            flow: flow_crown(a),
        }
    };
    scalp(s, &plain(fit, Texture::Straight, &style));
}

/// The hanging hair round the back and the sides of the head: columns
/// round the vertical axis to `reach` (degrees from the back, either
/// side), from under the scalp's shell (`lift` its thickness there) down
/// to `length` (m under the skull's centre); the hair falls straight
/// from the head's widest line, standing `out` off it and flaring a
/// little; the ends ragged, thinning to points; `curl` (m) its curls'
/// bulges.
#[allow(clippy::too_many_arguments)]
fn curtain(
    s: &mut Shape,
    fit: Fit,
    length: f32,
    reach: f32,
    lift: f32,
    out: f32,
    texture: Texture,
    curl: f32,
    seed: i32,
    cut: Cut,
) {
    let head = Head::get();
    let skull = head.skull;
    let helmets = Helmets::get();
    let n = (reach / 16.0).ceil() as usize;
    let cols: Vec<f32> = (0..=2 * n)
        .map(|i| (-reach + i as f32 * reach / n as f32).to_radians())
        .collect();
    // (4S F4: one row more than before, closer near the head, so the
    // hair flares out from under the scalp without a step.)
    const ROWS_N: usize = 8;
    let nx = cols.len();
    let ny = ROWS_N;
    // Horizontal rays from the vertical axis through the skull.
    let axis = |y: f32| skull + Vec3::new(0.0, y, 0.012);
    let outline = |th: f32, y: f32| {
        let o = axis(y);
        let d = Vec3::new(th.sin(), 0.0, th.cos());
        let mut best = 0.03f32;
        for t in head.all.iter().chain(head.neck_thick.iter()) {
            if let Some(k) = ray_triangle(o, d, t) {
                best = best.max(k);
            }
        }
        // The skull's smooth ellipsoid (its facets lie inside it) and,
        // bare, the envelope over the ears.
        let rel = o - skull;
        if let Some(k) = ray_ellipsoid(rel, d, Vec3::ZERO, Vec3::from(rider::SKULL_RADII)) {
            best = best.max(k);
        }
        if fit == Fit::Bare {
            let ear = Vec3::from(rider::face::EAR);
            for side in [-1.0f32, 1.0] {
                let c = Vec3::new(side * ear.x, ear.y, ear.z);
                if let Some(k) = ray_ellipsoid(rel, d, c, at::EAR_ENVELOPE) {
                    best = best.max(k + 0.001);
                }
            }
        }
        best
    };
    let helmet_first = |o: Vec3, d: Vec3| {
        let mut first = f32::MAX;
        for t in helmets.bins.tris.iter() {
            if let Some(k) = ray_triangle(o, d, t) {
                first = first.min(k);
            }
        }
        first
    };
    let mut outer = vec![Vec3::ZERO; nx * ny];
    let mut inner = vec![Vec3::ZERO; nx * ny];
    let mut col_o = vec![[0.0f32; 4]; nx * ny];
    let mut col_i = vec![[0.0f32; 4]; nx * ny];
    let mut rays = vec![(Vec3::ZERO, Vec3::ZERO); nx * ny];
    let mut reach_o = vec![0.0f32; nx * ny];
    let mut skin = vec![0.0f32; nx * ny];
    let mut thick_v = vec![0.0f32; nx * ny];
    for (i, &th) in cols.iter().enumerate() {
        let side = th.to_degrees().abs() / reach.max(1.0);
        let d = Vec3::new(th.sin(), 0.0, th.cos());
        // Towards the face the hair starts lower (in front of the ears it
        // comes from the sides' hair).
        let y_top = 0.028 - 0.04 * smooth((th.to_degrees().abs() - 75.0) / 35.0);
        // The ends: in locks of uneven length, shorter towards the face.
        let ragged =
            if i % 2 == 0 { 0.012 } else { -0.008 } * (0.5 + hash(i as i32, seed, 5)) * cut.ragged;
        let end = length * (1.0 - 0.22 * smooth((side - 0.55) / 0.45)) + ragged;
        let mut widest = 0.0f32;
        for j in 0..ny {
            let t = j as f32 / (ny - 1) as f32;
            let y = y_top - (end + y_top) * t.powf(1.15);
            let w = outline(th, y);
            widest = widest.max(w);
            let down = (y_top - y).max(0.0);
            let hb = hash(i as i32, j as i32, seed);
            let b = curl * (hb - 0.5) * smooth(t * 3.0);
            // Thick near the head, thinning to the ends.
            // A rounded section: fullest in the middle of the fall,
            // thinning to its sides; thick near the head, to the ends thin.
            let edge = th.to_degrees().abs() / reach.max(1.0);
            let round = (1.0 - edge * edge).max(0.0).sqrt();
            let thick = ((0.016 - 0.012 * t) * (0.35 + 0.65 * round)).max(0.003);
            // Above the head's widest line under the scalp's shell (its
            // lift is less at the sides), from there falling straight.
            let falling = smooth((widest - w) / 0.01);
            // (Under a helmet the hair is held in by the retention band
            // and lies closer along the neck to the collar.)
            let hang = if fit == Fit::Bare {
                widest
            } else {
                w + 0.45 * (widest - w)
            };
            // The flare grows over the first rows (4S F4: no step below
            // the scalp's edge).
            let ease = smooth(t * 3.2);
            // The waves (long wavy) and the turned-in ends (the bobs).
            let wave = cut.wave * (down / 0.045 * 2.0 * PI).sin() * smooth(t * 2.5);
            let turn = cut.turn_in * smooth((t - 0.55) / 0.45);
            let mut ro = hang
                + lift * (0.62 + 0.25 * falling)
                + (out + 0.012 * round * (1.0 - 0.5 * t)) * falling * ease
                + if fit == Fit::Bare { 0.06 } else { 0.015 } * down * down / length
                + (b + wave) * falling
                - turn * falling;
            ro = ro.max(w + thick + 0.002);
            if j == 0 {
                // Under the scalp's shell (bare, over the ears' envelope,
                // which the scalp's cells cut a little).
                let by_ear = if fit == Fit::Bare {
                    1.0 - smooth(((th.to_degrees().abs() - 95.0).abs() - 18.0) / 10.0)
                } else {
                    0.0
                };
                ro = w + 0.0005 + (lift * 0.4 - 0.0005) * (1.0 - by_ear);
            }
            let k = j * nx + i;
            rays[k] = (axis(y), d);
            reach_o[k] = ro;
            skin[k] = w;
            thick_v[k] = if j == ny - 1 { 0.0015 } else { thick };
            let flow = flow_fall(d);
            let hollow = if curl > 0.0 { 0.3 * (1.0 - hb) } else { 0.0 }
                + if cut.wave > 0.0 {
                    0.12 * (0.5 - 0.5 * (down / 0.045 * 2.0 * PI).cos())
                } else {
                    0.0
                };
            col_o[k] = rgba(1.0, 1.0 - 0.1 * t - hollow, flow, texture);
            col_i[k] = rgba(1.0, 0.55, flow, texture);
        }
    }
    if fit == Fit::Helmet {
        // Under every helmet part along the horizontal rays (the TT
        // helmet's tail, the retention bands, the straps), as the scalp.
        let o: Vec<Vec3> = rays.iter().map(|r| r.0).collect();
        let d: Vec<Vec3> = rays.iter().map(|r| r.1).collect();
        let base: Vec<f32> = skin.iter().map(|w| w + 0.0015).collect();
        press(
            &mut reach_o,
            &base,
            &d,
            &o,
            |_| true,
            |k| {
                let f = helmet_first(o[k], d[k]);
                (f < f32::MAX).then_some(f)
            },
            |k| {
                let (i, j) = ((k % nx) as i32, (k / nx) as i32);
                let mut out = Vec::new();
                for (di, dj) in [
                    (-1, 0),
                    (1, 0),
                    (0, -1),
                    (0, 1),
                    (1, 1),
                    (-1, -1),
                    (1, -1),
                    (-1, 1),
                ] {
                    let (ii, jj) = (i + di, j + dj);
                    if ii >= 0 && jj >= 0 && ii < nx as i32 && jj < ny as i32 {
                        out.push(jj as usize * nx + ii as usize);
                    }
                }
                out
            },
        );
    }
    let place = |reach_o: &[f32], outer: &mut [Vec3], inner: &mut [Vec3]| {
        for k in 0..nx * ny {
            let (o, d) = rays[k];
            let ro = reach_o[k];
            let ri = (ro - thick_v[k]).max(skin[k] + 0.001).min(ro - 0.0006);
            outer[k] = o + d * ro;
            inner[k] = o + d * ri;
        }
    };
    place(&reach_o, &mut outer, &mut inner);
    if fit == Fit::Helmet {
        // The ends join the outside to the inside across a row: those
        // edges must clear the helmets too (the retention band passes
        // between a row standing out and the next one pressed in).
        let helmets = Helmets::get();
        for _ in 0..20 {
            let mut lower = vec![false; nx * ny];
            for k in 0..nx * ny {
                let (i, j) = (k % nx, k / nx);
                for (di, dj) in [(0i32, 1i32), (1, 0), (1, 1), (-1, 1), (0, -1), (-1, 0)] {
                    let (ii, jj) = (i as i32 + di, j as i32 + dj);
                    if ii < 0 || jj < 0 || ii >= nx as i32 || jj >= ny as i32 {
                        continue;
                    }
                    let u = jj as usize * nx + ii as usize;
                    for (a, b) in [
                        (outer[k], outer[u]),
                        (outer[k], inner[u]),
                        (inner[k], inner[u]),
                    ] {
                        if helmets.crossed(a, b) {
                            lower[k] = true;
                            lower[u] = true;
                        }
                    }
                }
            }
            if !lower.iter().any(|x| *x) {
                break;
            }
            for k in 0..nx * ny {
                if lower[k] {
                    let floor = skin[k] + 0.0015;
                    reach_o[k] = floor + (reach_o[k] - floor).max(0.0) * 0.7;
                }
            }
            place(&reach_o, &mut outer, &mut inner);
        }
    }
    let centre = |p: Vec3| {
        let q = p - skull;
        Vec3::new(q.x, 0.0, q.z - 0.012).normalize_or(Vec3::Z)
    };
    Grid {
        nx,
        ny,
        wrap: false,
        pole: false,
        pos: outer.clone(),
        col: col_o.clone(),
        uv: Vec::new(),
    }
    .emit(s, |_, _| true, centre);
    // The inside (seen from below and through the ends).
    let rows_in: Vec<usize> = (0..ny).collect();
    let pick = |v: &[Vec3]| -> Vec<Vec3> {
        rows_in
            .iter()
            .flat_map(|j| (0..nx).map(move |i| v[j * nx + i]))
            .collect()
    };
    let pick_c = |v: &[[f32; 4]]| -> Vec<[f32; 4]> {
        rows_in
            .iter()
            .flat_map(|j| (0..nx).map(move |i| v[j * nx + i]))
            .collect()
    };
    Grid {
        nx,
        ny: rows_in.len(),
        wrap: false,
        pole: false,
        pos: pick(&inner),
        col: pick_c(&col_i),
        uv: Vec::new(),
    }
    .emit(s, |_, _| true, |p| -centre(p));
    // The ends: outer to inner along the bottom and the two sides.
    let mut verts = Vec::new();
    let mut colours = Vec::new();
    let mut tris = Vec::new();
    // Each strip's triangles face `want`: the bottom down, each side out
    // of the fall round the axis (along the column's azimuth). Which way
    // a triangle faces is decided by its strip, never by where it lies:
    // a side lies in the vertical plane of its column, so its normal has
    // no y but rounding, and testing that against "down" turned some
    // triangles by the platform's sin / cos (Windows, 2026-11-30).
    let mut wants = Vec::new();
    let mut strip = |a: Vec<usize>, b: Vec<usize>, want: Vec3| {
        let base = verts.len() as u32;
        for (x, y) in a.iter().zip(&b) {
            verts.push(outer[*x]);
            colours.push(col_o[*x]);
            verts.push(inner[*y]);
            colours.push(col_i[*y]);
        }
        for e in 0..a.len() as u32 - 1 {
            let (p, q) = (base + 2 * e, base + 2 * e + 2);
            tris.push([p, p + 1, q]);
            tris.push([q, p + 1, q + 1]);
            wants.extend([want; 2]);
        }
    };
    strip(
        (0..nx).map(|i| (ny - 1) * nx + i).collect(),
        (0..nx).map(|i| (ny - 1) * nx + i).collect(),
        Vec3::NEG_Y,
    );
    for i in [0, nx - 1] {
        let th = cols[i];
        let out = Vec3::new(th.cos(), 0.0, -th.sin()) * th.signum();
        strip(
            rows_in.iter().map(|j| j * nx + i).collect(),
            rows_in.iter().map(|j| j * nx + i).collect(),
            out,
        );
    }
    let margin = orient(&mut tris, &verts, &wants);
    assert!(
        margin > ORIENT_MARGIN,
        "a curtain's end faces its way by {margin} only"
    );
    add(s, &verts, &tris, &colours);
}

/// The scalp of the long styles: parted in the middle, falling; bare it
/// covers the ears; under a helmet it is tucked behind them (the straps
/// pass in front of and behind them).
fn long_scalp(s: &mut Shape, fit: Fit, texture: Texture, lift: f32, curl: f32, seed: i32) {
    let style = move |a: At| {
        let thd = a.th.to_degrees().abs();
        let phd = a.ph.to_degrees();
        let dense = if fit == Fit::Bare {
            let side = smooth((thd - 62.0) / 16.0) * (1.0 - smooth((thd - 114.0) / 5.0));
            natural(a.th, a.ph, 5.5).max(side * smooth((114.0 - phd) / 6.0))
        } else {
            natural(a.th, a.ph, 5.5)
        };
        let part = (1.0 - smooth((180.0 - thd) / 3.5)) * smooth((phd - 24.0) / 10.0);
        let b = if curl > 0.0 {
            bumps(a, 10.0, seed)
        } else {
            0.5
        };
        V {
            dense: dense * (1.0 - 0.45 * part),
            lift: (lift * (0.75 + 0.35 * top(a)) + curl * b) * (1.0 - 0.6 * part),
            shade: (if curl > 0.0 { 0.7 + 0.3 * b } else { 1.0 }) * (1.0 - 0.3 * part),
            flow: flow_fall(a.d),
        }
    };
    let sc = Scalp {
        cols: columns(&COLS, &[176.0, -176.0]),
        ears: fit == Fit::Bare,
        ..plain(fit, texture, &style)
    };
    scalp(s, &sc);
}

/// How the long hair's ends are cut (4S F4): `ragged` the share of the
/// uneven locks (1: as the long styles had them), `turn_in` how far the
/// ends turn in towards the neck (m; the bobs), `wave` the waves' depth
/// (m; long wavy).
#[derive(Debug, Clone, Copy)]
struct Cut {
    ragged: f32,
    turn_in: f32,
    wave: f32,
}

impl Default for Cut {
    fn default() -> Self {
        Self {
            ragged: 1.0,
            turn_in: 0.0,
            wave: 0.0,
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn long_style(
    s: &mut Shape,
    fit: Fit,
    length: f32,
    texture: Texture,
    curl: f32,
    seed: i32,
    cut: Cut,
) {
    let lift = if fit == Fit::Bare { 0.011 } else { 0.007 } + curl;
    long_scalp(s, fit, texture, lift, curl, seed);
    let reach = if fit == Fit::Bare { 112.0 } else { 44.0 };
    let out = if fit == Fit::Bare {
        0.004 + curl * 1.5
    } else {
        0.002 + curl * 0.4
    };
    // (Under a helmet the curls lie flatter where they pass under the
    // retention band.)
    let bulge = if fit == Fit::Bare {
        curl * 1.6
    } else {
        curl * 0.5
    };
    curtain(s, fit, length, reach, lift, out, texture, bulge, seed, cut);
}

/// Hair combed back to a tie at `tie` (from the skull's centre), pulled
/// close to the head.
fn scraped(s: &mut Shape, fit: Fit, tie: Vec3, texture: Texture, part: bool) {
    let style = move |a: At| {
        let thd = a.th.to_degrees();
        // Two braids: a parting down the middle.
        let p = if part {
            (1.0 - smooth((180.0 - thd.abs()) / 4.0)) * smooth((a.ph.to_degrees() - 15.0) / 10.0)
        } else {
            0.0
        };
        let to = if part {
            Vec3::new(tie.x.abs() * thd.signum(), tie.y, tie.z)
        } else {
            tie
        };
        V {
            dense: natural(a.th, a.ph, 5.5) * (1.0 - 0.75 * p),
            lift: (0.0028 + 0.0025 * top(a)) * (1.0 - 0.7 * p),
            shade: 1.0 - 0.2 * p,
            flow: flow_to(a.d, to),
        }
    };
    let sc = Scalp {
        cols: if part {
            columns(&COLS, &[176.0, -176.0])
        } else {
            columns(&COLS, &[])
        },
        ..plain(fit, texture, &style)
    };
    scalp(s, &sc);
}

/// What a style builds (4S F4): its shapes – the hair and the hair tie
/// (paint slot `hair_tie`, the look's tie colour) – and the locks that
/// hang free and swing as the rider pedals ([`Chain`]).
pub struct Out {
    pub parts: Parts,
    chains: Vec<Hang>,
}

/// A lock that hangs free: its path (from the root down) and the
/// vertices it was built with in each slot (`[hair, tie]`, from … to).
struct Hang {
    path: Vec<Vec3>,
    from: [usize; 2],
    to: [usize; 2],
    reach: f32,
}

impl Out {
    fn new() -> Self {
        Self {
            parts: Parts::new(),
            chains: Vec::new(),
        }
    }

    fn hair(&mut self) -> &mut Shape {
        self.parts.slot("hair")
    }

    fn tie(&mut self) -> &mut Shape {
        self.parts.slot(TIE_SLOT)
    }

    /// The vertices built so far in `[hair, tie]`.
    fn mark(&mut self) -> [usize; 2] {
        [self.hair().positions.len(), self.tie().positions.len()]
    }

    /// Everything built since `from` hangs free along `path` (from its
    /// root down) and swings.
    fn hang(&mut self, from: [usize; 2], path: Vec<Vec3>, reach: f32) {
        let to = self.mark();
        self.chains.push(Hang {
            path,
            from,
            to,
            reach,
        });
    }
}

/// The hair tie's paint slot (4S F4).
pub const TIE_SLOT: &str = "hair_tie";

/// The segments of a swinging lock (4S F4): joints at its root and at a
/// third and two thirds of its length.
pub const SWING_SEGMENTS: usize = 3;

/// The share of a lock's length at its root that stays on the head (its
/// tie and where it leaves the head); the first joint is there.
pub const SWING_ROOT: f32 = 0.12;

/// A lock that swings (4S F4): its joints (rest pose, model coordinates;
/// the first at its root) and each segment's shapes, which turn about
/// their joint – a short chain, each joint below the one before.
#[derive(Debug, Clone)]
pub struct Chain {
    pub joints: [Vec3; SWING_SEGMENTS],
    pub segments: Vec<Parts>,
    /// The share of the swing's range (`crate::hair_swing`) this lock
    /// turns (1: a tail at the middle; less for the braids at the sides,
    /// beside the helmets' straps and the ears).
    pub reach: f32,
}

/// A hair piece as the rider file holds it: what sits on the head and
/// the chains that swing.
#[derive(Debug, Clone)]
pub struct Piece {
    pub parts: Parts,
    pub chains: Vec<Chain>,
}

/// The triangles `tris` (indices of triangles) of `s` as a shape of their
/// own (the vertices they use, in order).
fn sub_shape(s: &Shape, tris: &[usize]) -> Shape {
    let mut map = vec![u32::MAX; s.positions.len()];
    let mut out = Shape::default();
    let colours = s.colours();
    let uvs = s.uv_list();
    let (mut cs, mut us) = (Vec::new(), Vec::new());
    for t in tris {
        for k in 0..3 {
            let v = s.indices[t * 3 + k] as usize;
            if map[v] == u32::MAX {
                map[v] = out.positions.len() as u32;
                out.positions.push(s.positions[v]);
                out.normals.push(s.normals[v]);
                cs.push(colours.get(v).copied().unwrap_or([1.0; 4]));
                us.push(uvs.get(v).copied().unwrap_or([0.0; 2]));
            }
            out.indices.push(map[v]);
        }
    }
    if !s.colors.is_empty() {
        out.colors = cs;
    }
    if !s.uvs.is_empty() {
        out.uvs = us;
    }
    out
}

/// Where along `path` (m from its start) the point nearest to `p` lies.
fn along(path: &[Vec3], p: Vec3) -> f32 {
    let mut best = (f32::MAX, 0.0f32);
    let mut run = 0.0;
    for w in path.windows(2) {
        let d = w[1] - w[0];
        let len = d.length().max(1e-9);
        let u = ((p - w[0]).dot(d) / (len * len)).clamp(0.0, 1.0);
        let dist = p.distance(w[0] + d * u);
        if dist < best.0 {
            best = (dist, run + u * len);
        }
        run += len;
    }
    best.1
}

/// The point `s` m along `path`.
fn point_along(path: &[Vec3], s: f32) -> Vec3 {
    let mut run = 0.0;
    for w in path.windows(2) {
        let len = w[0].distance(w[1]);
        if run + len >= s {
            return w[0] + (w[1] - w[0]) * ((s - run) / len.max(1e-9));
        }
        run += len;
    }
    path[path.len() - 1]
}

impl Out {
    /// The piece: the chains' triangles moved to their segments (by
    /// where along the lock each triangle's middle lies), the rest stays
    /// on the head.
    fn split(self) -> Piece {
        let mut fixed = Parts::new();
        let mut chains: Vec<Chain> = self
            .chains
            .iter()
            .map(|h| {
                let total: f32 = h.path.windows(2).map(|w| w[0].distance(w[1])).sum();
                let start = total * SWING_ROOT;
                Chain {
                    joints: std::array::from_fn(|k| {
                        point_along(
                            &h.path,
                            start + (total - start) * k as f32 / SWING_SEGMENTS as f32,
                        )
                    }),
                    segments: vec![Parts::new(); SWING_SEGMENTS],
                    reach: h.reach,
                }
            })
            .collect();
        for (slot, shape) in self.parts.shapes() {
            let k = usize::from(slot == TIE_SLOT);
            let mut keep = Vec::new();
            let mut seg: Vec<Vec<Vec<usize>>> =
                vec![vec![Vec::new(); SWING_SEGMENTS]; self.chains.len()];
            for t in 0..shape.indices.len() / 3 {
                let v = shape.indices[t * 3] as usize;
                let c = self
                    .chains
                    .iter()
                    .position(|h| (h.from[k]..h.to[k]).contains(&v));
                // (The root of the lock, where it leaves the head and its
                // tie, stays on the head.)
                let at = c.and_then(|c| {
                    let h = &self.chains[c];
                    let mid = (0..3)
                        .map(|j| shape.positions[shape.indices[t * 3 + j] as usize])
                        .sum::<Vec3>()
                        / 3.0;
                    let total: f32 = h.path.windows(2).map(|w| w[0].distance(w[1])).sum();
                    let s = along(&h.path, mid) / total.max(1e-6);
                    (s >= SWING_ROOT).then(|| {
                        let u = (s - SWING_ROOT) / (1.0 - SWING_ROOT);
                        (
                            c,
                            ((u * SWING_SEGMENTS as f32) as usize).min(SWING_SEGMENTS - 1),
                        )
                    })
                });
                match at {
                    None => keep.push(t),
                    Some((c, i)) => seg[c][i].push(t),
                }
            }
            *fixed.slot(slot) = sub_shape(shape, &keep);
            for (c, segs) in seg.iter().enumerate() {
                for (i, tris) in segs.iter().enumerate() {
                    if !tris.is_empty() {
                        *chains[c].segments[i].slot(slot) = sub_shape(shape, tris);
                    }
                }
            }
        }
        Piece {
            parts: fixed,
            chains,
        }
    }
}

/// A ponytail from the tie at `tie_at` (from the skull's centre), out
/// along `out` and falling `drop` (m); it swings (4S F4). Reworked in
/// F4 so it reads as a ponytail: fuller from the tie, swelling and
/// tapering to a soft point.
fn tail(o: &mut Out, tie_at: Vec3, out: Vec3, drop: f32, girth: f32) {
    let t0 = on_head(tie_at, 0.012);
    let out = out.normalize();
    let down = Vec3::new(0.0, -1.0, 0.18).normalize();
    const N: usize = 11;
    let path: Vec<Vec3> = (0..N)
        .map(|k| {
            let u = k as f32 / (N - 1) as f32;
            t0 - out * 0.006 + out * 0.045 * (1.0 - (1.0 - u).powi(3)) + down * drop * u.powf(1.3)
        })
        .collect();
    let radii: Vec<f32> = (0..N)
        .map(|k| {
            let u = k as f32 / (N - 1) as f32;
            let swell = 1.0 + 0.7 * (u * PI * 1.05).sin().max(0.0);
            girth * (0.4 + 0.45 * smooth(u * 4.0)) * swell * (1.0 - 0.88 * u.powf(2.0))
        })
        .collect();
    let from = o.mark();
    lock(
        o.hair(),
        &path,
        &radii,
        8,
        Texture::Straight,
        0.0,
        None,
        |t| 1.0 - 0.12 * t,
    );
    o.hang(from, path, 1.0);
    tie(o.tie(), t0 + out * 0.003, out, girth * 0.55);
}

/// A bun at `centre` (from the skull's centre), its tie towards the head
/// (`toward`); `messy`: loose and uneven, `braided`: a plait wound round
/// its base.
fn bun(o: &mut Out, centre: Vec3, toward: Vec3, r: Vec3, messy: f32, braided: bool) {
    let c = on_head(centre, r.z * 1.05);
    // Wound round its axis (towards the head): the flow spirals.
    let axis = toward.normalize();
    let e1 = axis.any_orthonormal_vector();
    let e2 = axis.cross(e1);
    const SIDES: usize = 10;
    const BANDS: usize = 6;
    let texture = if braided {
        Texture::Braided
    } else {
        Texture::Straight
    };
    let mut verts = vec![c - axis * r.z];
    let mut colours = vec![rgba(1.0, 0.85, 0.02, texture)];
    for b in 1..BANDS {
        let v = b as f32 / BANDS as f32 * PI;
        for i in 0..SIDES {
            let u = i as f32 / SIDES as f32 * 2.0 * PI;
            let e = e1 * u.cos() + e2 * u.sin();
            let lump = messy * (hash(i as i32, b as i32, 41) - 0.5);
            let wob = 1.0 + 0.05 * ((u * 3.0 + v * 2.0).sin()) + lump;
            verts.push(c - axis * r.z * v.cos() + e * r.x * v.sin() * wob);
            let around = if u > PI { 2.0 * PI - u } else { u };
            colours.push(rgba(
                1.0,
                (0.8 + 0.2 * v.sin()) * (1.0 - 1.2 * lump.abs()),
                0.02 + around * 0.02 + v * 0.03,
                texture,
            ));
        }
    }
    let back = verts.len() as u32;
    verts.push(c + axis * r.z);
    colours.push(rgba(1.0, 0.6, 0.02, texture));
    let mut tris = Vec::new();
    for i in 0..SIDES as u32 {
        let n = SIDES as u32;
        tris.push([0, 1 + (i + 1) % n, 1 + i]);
        for b in 0..BANDS as u32 - 2 {
            let a0 = 1 + b * n + i;
            let a1 = 1 + b * n + (i + 1) % n;
            tris.push([a0, a1, a0 + n]);
            tris.push([a1, a1 + n, a0 + n]);
        }
        let last = 1 + (BANDS as u32 - 2) * n;
        tris.push([last + i, last + (i + 1) % n, back]);
    }
    for t in &mut tris {
        let [a, b, cc] = t.map(|k| verts[k as usize]);
        if (b - a).cross(cc - a).dot((a + b + cc) / 3.0 - c) < 0.0 {
            t.swap(1, 2);
        }
    }
    add(o.hair(), &verts, &tris, &colours);
    if braided {
        // A plait round the bun's base, where it meets the head.
        let ring: Vec<Vec3> = (0..=14)
            .map(|k| {
                let u = k as f32 / 14.0 * 2.0 * PI * 0.93;
                c - axis * r.z * 0.15 + (e1 * u.cos() + e2 * u.sin()) * r.x * 0.95
            })
            .collect();
        let radii = vec![r.x * 0.26; ring.len()];
        lock(
            o.hair(),
            &ring,
            &radii,
            5,
            Texture::Braided,
            0.45,
            Some((0.02, 0.22)),
            |_| 0.95,
        );
    }
    if messy > 0.0 {
        // Loose strands out of the bun.
        for k in 0..3i32 {
            let a = k as f32 * 2.1 + 0.4;
            let dir = (e1 * a.cos() + e2 * a.sin()).normalize();
            let start = c + dir * r.x * 0.8 - axis * r.z * 0.2;
            let path = [
                start,
                start + dir * 0.012 - axis * 0.006,
                start + dir * 0.022 + Vec3::new(0.0, -0.01, 0.0) - axis * 0.004,
            ];
            lock(
                o.hair(),
                &path,
                &[0.004, 0.003, 0.0015],
                4,
                Texture::Straight,
                0.0,
                None,
                |_| 0.9,
            );
        }
    }
    tie(o.tie(), c + axis * r.z * 0.75, axis, r.x * 0.5);
}

/// A plait from `from` to `to` (from the skull's centre), its end tied
/// with a tuft; it swings (4S F4). Reworked in F4: thicker, the plait's
/// lobes deeper, so it reads as a braid and not as a cord.
fn braid(o: &mut Out, from: Vec3, to: Vec3, girth: f32, sides: usize, n: usize, reach: f32) {
    let skull = rider::skull_centre();
    let (a, b) = (on_head(from, girth * 0.6), skull + to);
    let path: Vec<Vec3> = (0..n)
        .map(|k| {
            let u = k as f32 / (n - 1) as f32;
            // Hanging in a slight curve, away from the neck.
            a + (b - a) * u + Vec3::new(0.0, 0.0, 0.018 * (PI * u).sin())
        })
        .collect();
    let radii: Vec<f32> = (0..n)
        .map(|k| {
            let u = k as f32 / (n - 1) as f32;
            if k == n - 2 {
                girth * 0.45
            } else {
                girth * (1.0 - 0.4 * u)
            }
        })
        .collect();
    let from = o.mark();
    lock(
        o.hair(),
        &path[..n - 1],
        &radii[..n - 1],
        sides,
        Texture::Braided,
        0.45,
        Some((girth * 1.9, 0.26)),
        |_| 1.0,
    );
    // The tuft below the tie.
    let end = path[n - 2];
    let tuft = [end, end + (b - end) * 1.6];
    let dir = (tuft[1] - tuft[0]).normalize();
    tie(o.tie(), end, dir, girth * 0.42);
    lock(
        o.hair(),
        &[end - dir * 0.002, end + dir * 0.012, end + dir * 0.03],
        &[girth * 0.4, girth * 0.62, girth * 0.3],
        4,
        Texture::Straight,
        0.0,
        None,
        |_| 0.95,
    );
    let mut chain = path[..n - 1].to_vec();
    chain.push(end + dir * 0.03);
    o.hang(from, chain, reach);
}

/// A plait lying on the scalp (4S F4: the French braid down the middle,
/// the boxer braids either side): a strip of the scalp's grid along the
/// plane `x = x0` (m from the middle) from the hairline over the crown
/// to the nape, standing out as a ridge; under a helmet pressed under it
/// as every scalp is.
fn ridge(s: &mut Shape, fit: Fit, x0: f32, half: f32, height: f32) {
    // Rows: degrees from the side axis (the pole at +x), around 90 ∓ the
    // offset; columns round the side axis from the forehead over the top
    // to the nape.
    let r0 = (x0 / 0.078).clamp(-0.9, 0.9).acos_st().to_degrees();
    let rows: Vec<f32> = (0..=4)
        .map(|k| (r0 - half + k as f32 * half / 2.0).to_radians())
        .collect();
    // (Under a helmet only below its rim at the back, where it shows:
    // over the crown the shell covers it and presses it flat.)
    let (first, n, step) = if fit == Fit::Bare {
        (-75.0, 15, 16.5)
    } else {
        (94.0, 6, 13.0)
    };
    let cols: Vec<f32> = (0..n)
        .map(|k| (first + k as f32 * step).to_radians())
        .collect();
    let last = first + (n - 1) as f32 * step;
    let frame = Frame {
        pole: Vec3::X,
        back: Vec3::Y,
        side: Vec3::Z,
    };
    let style = move |a: At| {
        let (cth, cph) = frame.angles(a.d);
        let off = (cph.to_degrees() - r0).abs() / half;
        let across = (1.0 - off * off).max(0.0);
        // The plait's crossings along it.
        let along = cth.to_degrees();
        let lobe = 0.5 + 0.5 * (along / 7.0 * PI).cos() * (1.0 - 2.0 * f32::from(off > 0.5));
        let ends = smooth((along - first) / 14.0) * smooth((last - along) / 14.0);
        let dense = natural(a.th, a.ph, 4.0) * smooth(across * 2.2) * ends;
        V {
            dense,
            lift: 0.003 + height * across.sqrt() * (0.8 + 0.2 * lobe),
            shade: 0.8 + 0.2 * lobe,
            flow: 0.02 + off * 0.03 + 0.5 * cth.abs() * 0.09,
        }
    };
    let sc = Scalp {
        frame,
        cols,
        rows,
        ears: false,
        wrap: false,
        texture: Texture::Braided,
        fit,
        style: &style,
    };
    scalp(s, &sc);
}

/// Where the tails and braids come out under a helmet (4S F4): at the
/// nape below every helmet's strap cradle (and the TT helmet's tail).
const UNDER_TIE: Vec3 = Vec3::new(0.0, -0.088, 0.075);

/// The share of the swing's range the braids at the sides use (beside
/// the helmets' straps and the ears).
const SIDE_REACH: f32 = 0.5;

/// The share of the swing's range the locks of hair piece node `piece`
/// (bare or under a helmet) use: [`Chain::reach`] by the node's name, for
/// the renderer, which has only the nodes.
pub fn swing_reach(piece: &str) -> f32 {
    let base = piece.strip_suffix("_bare").unwrap_or(piece);
    if base == rider::opt::HAIR_BRAIDS || base == rider::opt::HAIR_BOXER_BRAIDS {
        SIDE_REACH
    } else {
        1.0
    }
}

/// The bun under a helmet, low at the nape (half axes, m; as built since
/// 4N *Hair*: it clears every helmet's cradle).
const UNDER_BUN: Vec3 = Vec3::new(0.033, 0.028, 0.024);

/// Hair combed back to a tie at `tie` (as [`scraped`]) with a messy
/// lift: bumps over the scalp, loose at the hairline.
fn scraped_messy(s: &mut Shape, fit: Fit, tie: Vec3) {
    let style = move |a: At| {
        let b = bumps(a, 11.0, 23);
        V {
            dense: natural(a.th, a.ph, 6.5),
            lift: 0.0034 + 0.0035 * top(a) + 0.0035 * b,
            shade: 0.82 + 0.18 * b,
            flow: flow_to(a.d, tie),
        }
    };
    scalp(s, &plain(fit, Texture::Wavy, &style));
}

/// Locs tied back at the nape: the scalp in ropes, seven locs from the
/// tie, fanning out a little and of uneven length.
fn locs(o: &mut Out, fit: Fit) {
    let tie_at = Vec3::new(0.0, -0.095, 0.075);
    scraped(o.hair(), fit, tie_at, Texture::Locs, false);
    let t0 = on_head(tie_at, 0.007);
    for k in 0..7i32 {
        let x = (k as f32 - 3.0) * 0.0045;
        let sway = hash(k, 1, 19) - 0.5;
        let len = 0.17 + 0.05 * hash(k, 2, 19);
        let back = 0.006 * ((k % 2) as f32);
        let path: Vec<Vec3> = (0..6)
            .map(|j| {
                let u = j as f32 / 5.0;
                on_head(tie_at + Vec3::new(x, 0.0, 0.0), 0.009)
                    + Vec3::new(
                        x * 1.8 * u + 0.012 * sway * u,
                        -len * u,
                        0.006 + back + 0.03 * (u * PI * 0.5).sin() - 0.012 * u * u,
                    )
            })
            .collect();
        let radii: Vec<f32> = (0..6).map(|j| 0.0058 - 0.0012 * j as f32 / 5.0).collect();
        lock(o.hair(), &path, &radii, 5, Texture::Locs, 0.3, None, |t| {
            0.92 + 0.08 * t
        });
    }
    tie(
        o.tie(),
        t0 + Vec3::new(0.0, 0.0, 0.004),
        Vec3::new(0.0, -0.4, 1.0),
        0.016,
    );
}

/// Cornrows: rows plaited flat on the scalp from the hairline to the
/// nape, the scalp showing in the partings between them.
fn cornrows(s: &mut Shape, fit: Fit) {
    // A frame whose rows run from front to back: the pole at the side.
    let frame = Frame {
        pole: Vec3::X,
        back: Vec3::Y,
        side: Vec3::Z,
    };
    // Rows (angle from the side) every 6.5°: plaits on the even ones.
    const PITCH: f32 = 174.0 / 26.0;
    let rows: Vec<f32> = (0..=26)
        .map(|k| (3.0 + k as f32 * PITCH).to_radians())
        .collect();
    // Columns: round the side axis from the forehead over the top to the
    // nape.
    let cols: Vec<f32> = (0..24)
        .map(|k| (-180.0 + k as f32 * 15.0).to_radians())
        .collect();
    let style = move |a: At| {
        let (cth, cph) = frame.angles(a.d);
        let along = cth;
        let phd = cph.to_degrees();
        let row = ((phd - 3.0) / PITCH).round();
        let on = (row as i32) % 2 == 0;
        let off = ((phd - 3.0) / PITCH - row).abs() * PITCH;
        let dense = natural(a.th, a.ph, 6.0);
        V {
            dense: dense * if on { 1.0 } else { 0.45 },
            lift: if on { 0.0045 } else { 0.0014 },
            shade: if on { 1.0 } else { 0.75 },
            flow: 0.02 + (off.to_radians() * 0.09) + 0.5 * along.abs() * 0.09,
        }
    };
    let sc = Scalp {
        frame,
        cols,
        rows,
        ears: false,
        wrap: true,
        texture: Texture::Braided,
        fit,
        style: &style,
    };
    scalp(s, &sc);
}

/// Every piece's shapes, built once.
pub struct Set {
    /// By [`PIECES`]: under a helmet, bare.
    pub under: Vec<Parts>,
    pub bare: Vec<Parts>,
    /// The fringe (4S F4): under a helmet, bare.
    pub fringe: [Parts; 2],
}

/// The pieces (built once per process).
pub fn set() -> &'static Set {
    static SET: OnceLock<Set> = OnceLock::new();
    SET.get_or_init(|| {
        let build =
            |fit: Fit| -> Vec<Parts> { (0..PIECES.len()).map(|k| style_parts(k, fit)).collect() };
        Set {
            under: build(Fit::Helmet),
            bare: build(Fit::Bare),
            fringe: [fringe_parts(Fit::Helmet), fringe_parts(Fit::Bare)],
        }
    })
}

/// The pieces split into what sits on the head and the chains that swing
/// (4S F4; built once per process).
pub fn pieces() -> &'static [Vec<Piece>; 2] {
    static P: OnceLock<[Vec<Piece>; 2]> = OnceLock::new();
    P.get_or_init(|| {
        [Fit::Helmet, Fit::Bare].map(|fit| {
            (0..PIECES.len())
                .map(|k| style_out(k, fit).split())
                .collect()
        })
    })
}

/// The shapes of piece `k` ([`PIECES`]), the swinging locks included.
pub fn style_parts(k: usize, fit: Fit) -> Parts {
    style_out(k, fit).parts
}

/// Piece `k` split for the rider file ([`Piece`]).
pub fn style_piece(k: usize, fit: Fit) -> Piece {
    style_out(k, fit).split()
}

/// What piece `k` ([`PIECES`]) builds.
fn style_out(k: usize, fit: Fit) -> Out {
    let mut o = Out::new();
    let bare_fit = fit == Fit::Bare;
    let cut = Cut::default();
    match k {
        0 => short(o.hair(), fit),
        1 => buzz(o.hair(), fit),
        2 => long_style(o.hair(), fit, 0.2, Texture::Straight, 0.0, 2, cut),
        3 => {
            // High; under a helmet below the retention band and the TT
            // helmet's tail, at the nape.
            let at = if bare_fit {
                Vec3::new(0.0, 0.035, 0.094)
            } else {
                UNDER_TIE
            };
            scraped(o.hair(), fit, at, Texture::Straight, false);
            // (Under a helmet out and down below the TT helmet's tail.)
            let out = if bare_fit {
                Vec3::new(0.0, 0.3, 1.0)
            } else {
                Vec3::new(0.0, -0.6, 1.0)
            };
            tail(&mut o, at, out, 0.17, 0.022);
        }
        4 => {
            // On the crown; under a helmet worn low at the nape.
            let (at, toward) = if bare_fit {
                (Vec3::new(0.0, 0.082, 0.083), Vec3::new(0.0, -0.72, -0.7))
            } else {
                (Vec3::new(0.0, -0.098, 0.086), Vec3::new(0.0, 0.25, -1.0))
            };
            let tie_at = at - toward.normalize() * 0.02;
            scraped(o.hair(), fit, tie_at, Texture::Straight, false);
            if bare_fit {
                bun(
                    &mut o,
                    at + toward.normalize() * -0.008,
                    toward,
                    Vec3::new(0.039, 0.034, 0.029),
                    0.0,
                    false,
                );
            } else {
                bun(&mut o, at, toward, UNDER_BUN, 0.0, false);
            }
        }
        5 => shaved(o.hair(), fit),
        6 => crew_cut(o.hair(), fit),
        7 => textured(o.hair(), fit),
        8 => side_part(o.hair(), fit),
        9 => curls(o.hair(), fit),
        10 => afro(o.hair(), fit),
        11 => pixie(o.hair(), fit),
        12 => long_style(o.hair(), fit, 0.13, Texture::Straight, 0.0, 3, cut),
        13 => long_style(o.hair(), fit, 0.19, Texture::Curly, 0.0075, 5, cut),
        14 => {
            scraped(o.hair(), fit, UNDER_TIE, Texture::Straight, false);
            tail(
                &mut o,
                UNDER_TIE,
                Vec3::new(0.0, -0.6, 1.0).normalize(),
                0.17,
                0.021,
            );
        }
        15 => {
            let at = Vec3::new(0.0, -0.075, 0.084);
            scraped(o.hair(), fit, at, Texture::Straight, false);
            braid(
                &mut o,
                at + Vec3::new(0.0, -0.004, 0.008),
                Vec3::new(0.0, -0.25, 0.1),
                0.019,
                6,
                13,
                1.0,
            );
        }
        16 => {
            let at = Vec3::new(0.052, -0.07, 0.066);
            scraped(o.hair(), fit, at, Texture::Straight, true);
            for side in [-1.0f32, 1.0] {
                braid(
                    &mut o,
                    Vec3::new(side * at.x, at.y, at.z + 0.006),
                    Vec3::new(side * 0.072, -0.235, 0.082),
                    0.0155,
                    6,
                    if bare_fit { 13 } else { 12 },
                    SIDE_REACH,
                );
            }
        }
        17 => {
            let at = Vec3::new(0.0, -0.098, 0.086);
            let toward = Vec3::new(0.0, 0.25, -1.0);
            scraped(
                o.hair(),
                fit,
                at - toward.normalize() * 0.02,
                Texture::Straight,
                false,
            );
            bun(&mut o, at, toward, UNDER_BUN, 0.0, false);
        }
        18 => locs(&mut o, fit),
        19 => cornrows(o.hair(), fit),
        // 4S F4: the French braid – down the middle of the scalp, then
        // hanging free from the nape.
        20 => {
            let at = Vec3::new(0.0, -0.082, 0.08);
            scraped(o.hair(), fit, at, Texture::Straight, false);
            ridge(o.hair(), fit, 0.0, 13.0, 0.006);
            braid(
                &mut o,
                at + Vec3::new(0.0, -0.004, 0.006),
                Vec3::new(0.0, -0.24, 0.1),
                0.017,
                6,
                13,
                1.0,
            );
        }
        // Two boxer braids, close to the head either side of a parting,
        // hanging free from the nape.
        21 => {
            let at = Vec3::new(0.036, -0.084, 0.074);
            // (Under a helmet the parting is under the shell: none.)
            scraped(o.hair(), fit, at, Texture::Straight, bare_fit);
            for side in [-1.0f32, 1.0] {
                ridge(o.hair(), fit, side * 0.03, 11.0, 0.0055);
                braid(
                    &mut o,
                    Vec3::new(side * at.x, at.y, at.z + 0.004),
                    Vec3::new(side * 0.05, -0.23, 0.092),
                    0.0145,
                    if bare_fit { 6 } else { 5 },
                    11,
                    SIDE_REACH,
                );
            }
        }
        // A messy bun: high bare, at the nape under a helmet.
        22 => {
            let (at, toward) = if bare_fit {
                (Vec3::new(0.0, 0.07, 0.09), Vec3::new(0.0, -0.6, -0.8))
            } else {
                (Vec3::new(0.0, -0.098, 0.086), Vec3::new(0.0, 0.25, -1.0))
            };
            scraped_messy(o.hair(), fit, at - toward.normalize() * 0.02);
            let r = if bare_fit {
                Vec3::new(0.041, 0.035, 0.03)
            } else {
                UNDER_BUN
            };
            bun(
                &mut o,
                at,
                toward,
                r,
                if bare_fit { 0.16 } else { 0.08 },
                false,
            );
        }
        // A braided bun: a bun with a plait wound round it.
        23 => {
            let (at, toward) = if bare_fit {
                (Vec3::new(0.0, 0.06, 0.094), Vec3::new(0.0, -0.55, -0.85))
            } else {
                (Vec3::new(0.0, -0.098, 0.086), Vec3::new(0.0, 0.25, -1.0))
            };
            scraped(
                o.hair(),
                fit,
                at - toward.normalize() * 0.02,
                Texture::Straight,
                false,
            );
            let r = if bare_fit {
                Vec3::new(0.038, 0.033, 0.028)
            } else {
                UNDER_BUN * 0.92
            };
            bun(&mut o, at, toward, r, 0.0, true);
        }
        // Half-up: long hair, the top part tied at the back of the head.
        24 => {
            long_style(o.hair(), fit, 0.17, Texture::Straight, 0.0, 7, cut);
            let (at, out) = if bare_fit {
                (Vec3::new(0.0, 0.0, 0.1), Vec3::new(0.0, -0.2, 1.0))
            } else {
                (Vec3::new(0.0, -0.075, 0.086), Vec3::new(0.0, -0.5, 1.0))
            };
            let t0 = on_head(at, if bare_fit { 0.016 } else { 0.012 });
            let dir = out.normalize();
            let path = [
                t0 - dir * 0.004,
                t0 + dir * 0.01 + Vec3::new(0.0, -0.012, 0.0),
                t0 + dir * 0.016 + Vec3::new(0.0, -0.04, 0.0),
                t0 + dir * 0.014 + Vec3::new(0.0, -0.065, 0.0),
            ];
            lock(
                o.hair(),
                &path,
                &[0.009, 0.011, 0.008, 0.003],
                6,
                Texture::Straight,
                0.0,
                None,
                |t| 1.0 - 0.1 * t,
            );
            tie(o.tie(), t0, dir, 0.007);
        }
        // Bob: chin length, the ends turned in, an even cut.
        25 => long_style(
            o.hair(),
            fit,
            0.095,
            Texture::Straight,
            0.0,
            9,
            Cut {
                ragged: 0.25,
                turn_in: 0.009,
                wave: 0.0,
            },
        ),
        // Long bob: to the neck, the ends turned in.
        26 => long_style(
            o.hair(),
            fit,
            0.145,
            Texture::Straight,
            0.0,
            11,
            Cut {
                ragged: 0.35,
                turn_in: 0.007,
                wave: 0.0,
            },
        ),
        // Long wavy: long hair in soft waves.
        _ => long_style(
            o.hair(),
            fit,
            0.2,
            Texture::Wavy,
            0.0,
            13,
            Cut {
                ragged: 0.8,
                turn_in: 0.0,
                wave: 0.0045,
            },
        ),
    }
    o
}

/// The fringe (4S F4: a fringe as an extra on any style): hair from
/// behind the front hairline combed forward onto the forehead, cut
/// straight a finger's breadth above the brows; its top thins away under
/// the style's own hair. Under a helmet it is pressed under the shell
/// and the band like every scalp and falls from under the brim.
pub fn fringe_parts(fit: Fit) -> Parts {
    let mut p = Parts::new();
    // (Under a helmet a little fuller: the coarser grid stays off the
    // brows and the temples.)
    let k = if fit == Fit::Bare { 1.2 } else { 1.6 };
    let style = move |a: At| {
        let thd = a.th.to_degrees();
        let phd = a.ph.to_degrees();
        // Across the forehead between the temples (azimuth 180 the
        // middle), from 14° behind the hairline to 22° in front of it.
        // (Under a helmet narrower: it falls from under the brim.)
        let across = if fit == Fit::Bare {
            smooth((thd.abs() - 124.0) / 18.0)
        } else {
            smooth((thd.abs() - 141.0) / 14.0)
        };
        let line = hairline(thd);
        // (Under a helmet only what falls from under the brim.)
        let behind = if fit == Fit::Bare {
            smooth((phd - (line - 16.0)) / 6.0)
        } else {
            smooth((phd - 69.0) / 6.0)
        };
        // The cut: straight across, a little lower in the middle.
        let cut = line + 18.0 + 3.0 * smooth((thd.abs() - 150.0) / 30.0);
        let ends = 1.0 - smooth((phd - cut) / 4.0);
        let b = bumps(a, 6.0, 31);
        V {
            dense: across * behind * ends,
            lift: (0.0045 + 0.002 * b) * k * (0.6 + 0.4 * smooth((phd - line + 4.0) / 8.0)),
            shade: 0.88 + 0.12 * b,
            // Combed forward: lines down the forehead.
            flow: 0.02 + (thd.abs() - 128.0).max(0.0).to_radians() * 0.09,
        }
    };
    // (Under a helmet a coarser grid: the fringe falls from under the
    // brim, and with the heaviest piece and helmet the rider keeps its
    // budget, `rider_split::FRINGE_UNDER_BUDGET`.)
    let (rows, cols): (&[f32], &[f32]) = if fit == Fit::Bare {
        (
            &[54.0, 62.0, 69.0, 76.0, 83.0, 90.0, 96.0, 102.0],
            &[
                118.0, 128.0, 138.0, 148.0, 158.0, 169.0, 180.0, -169.0, -158.0, -148.0, -138.0,
                -128.0, -118.0,
            ],
        )
    } else {
        (
            &[68.0, 77.0, 85.0, 93.0, 102.0],
            &[
                140.0, 150.0, 160.0, 170.0, 180.0, -170.0, -160.0, -150.0, -140.0,
            ],
        )
    };
    let rows: Vec<f32> = rows.iter().map(|r| r.to_radians()).collect();
    let cols: Vec<f32> = cols.iter().map(|c| c.to_radians()).collect();
    let sc = Scalp {
        cols,
        rows,
        wrap: false,
        ..plain(fit, Texture::Straight, &style)
    };
    scalp(p.slot("hair"), &sc);
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_style_but_bald_has_its_own_piece() {
        use ocw_core::character::HAIR_STYLES;
        let mut seen = Vec::new();
        for i in 0..HAIR_STYLES.len() as u8 {
            match piece(i) {
                None => assert_eq!(HAIR_STYLES[i as usize], "Bald"),
                Some(p) => {
                    assert!(!seen.contains(&p), "{p} twice");
                    seen.push(p);
                }
            }
        }
        assert_eq!(seen.len(), PIECES.len());
    }

    fn shape(p: &Parts) -> &Shape {
        p.shapes().find(|(s, _)| *s == "hair").expect("hair").1
    }

    /// Every piece worn with `fit` and its name, the fringe last (4S F4).
    fn named(fit: Fit) -> Vec<(&'static str, &'static Parts)> {
        let s = set();
        let (list, fringe) = if fit == Fit::Helmet {
            (&s.under, &s.fringe[0])
        } else {
            (&s.bare, &s.fringe[1])
        };
        PIECES
            .iter()
            .copied()
            .zip(list.iter())
            .chain([(rider::opt::HAIR_FRINGE, fringe)])
            .collect()
    }

    /// The head joint is at the top of the neck. On a head turn the
    /// close cuts used to reach 24–26 mm below it, leaving a point
    /// sticking out behind the slimmer figures in profile.
    #[test]
    fn short_hair_stops_at_the_nape() {
        use crate::rider::body::{TORSO, TORSO_PIVOT};
        let joint = Vec3::from(TORSO_PIVOT) + Vec3::Y * TORSO + Vec3::from(rider::HEAD_JOINT);
        for fit in [Fit::Helmet, Fit::Bare] {
            for k in [0, 1] {
                let piece = style_parts(k, fit);
                let hair = shape(&piece);
                let lowest = hair
                    .positions
                    .iter()
                    .zip(&hair.colors)
                    .filter(|(p, c)| p.z > joint.z && c[0] > 0.33)
                    .map(|(p, _)| p.y - joint.y)
                    .reduce(f32::min)
                    .expect("back of the head");
                assert!((-0.010..0.010).contains(&lowest), "{k} {fit:?} {lowest}");
            }
        }
    }

    /// Every piece the same, bit for bit, built twice; every number
    /// finite; the vertex colours in range.
    #[test]
    fn the_pieces_are_deterministic() {
        for fit in [Fit::Helmet, Fit::Bare] {
            for (k, name) in PIECES.iter().enumerate() {
                let (a, b) = (style_parts(k, fit), style_parts(k, fit));
                let (a, b) = (shape(&a), shape(&b));
                assert_eq!(a.positions, b.positions, "{name}");
                assert_eq!(a.colors, b.colors, "{name}");
                assert_eq!(a.indices, b.indices, "{name}");
                assert!(a.positions.iter().all(|p| p.is_finite()));
                assert!(a.normals.iter().all(|n| n.is_finite()));
                assert!(
                    a.colors.iter().flatten().all(|c| (0.0..=1.0).contains(c)),
                    "{name}"
                );
                assert_eq!(a.colors.len(), a.positions.len());
            }
        }
    }

    /// Which way a triangle faces never hangs on a near tie (the files
    /// are the same on every platform; bug 2026-11-30: one triangle of
    /// `wear/hair-mid`'s side turned by Windows' sin / cos): the long
    /// styles' curtains build (`curtain` asserts [`ORIENT_MARGIN`]), and
    /// their sides face out of the fall, the bottom down.
    #[test]
    fn the_curtains_face_their_way_on_every_platform() {
        for fit in [Fit::Helmet, Fit::Bare] {
            for k in [2, 12, 13, 24, 25, 26, 27] {
                let p = style_parts(k, fit);
                let s = shape(&p);
                assert!(!s.indices.is_empty(), "{}", PIECES[k]);
            }
        }
        // A side in the vertical plane: its normal's y is rounding only,
        // and "down" would be a tie – refused by the margin.
        let verts = [
            Vec3::new(0.05, 0.0, -0.04),
            Vec3::new(0.052, 0.0, -0.042),
            Vec3::new(0.05, -0.02, -0.04),
        ];
        let mut tris = [[0, 1, 2]];
        assert!(orient(&mut tris, &verts, &[Vec3::NEG_Y]) < ORIENT_MARGIN);
        let out = Vec3::new(0.719, 0.0, 0.695);
        let mut a = [[0, 1, 2]];
        let mut b = [[0, 2, 1]];
        assert!(orient(&mut a, &verts, &[out]) > 0.9);
        assert!(orient(&mut b, &verts, &[out]) > 0.9);
        let n = |t: [u32; 3]| {
            let [p, q, r] = t.map(|k| verts[k as usize]);
            (q - p).cross(r - p)
        };
        assert!(n(a[0]).dot(out) > 0.0 && n(b[0]).dot(out) > 0.0);
    }

    /// Every piece in its file's budget (`rider_split::HAIR_BUDGET` bare,
    /// `HAIR_UNDER_BUDGET` under a helmet, 4S F4), the fringe in its own;
    /// the split pieces keep every triangle.
    #[test]
    fn every_piece_keeps_its_budget() {
        use crate::rider_split::{
            FRINGE_BUDGET, FRINGE_UNDER_BUDGET, HAIR_BUDGET, HAIR_UNDER_BUDGET,
        };
        let mut over = Vec::new();
        for (fit, cap, fringe_cap) in [
            (Fit::Helmet, HAIR_UNDER_BUDGET, FRINGE_UNDER_BUDGET),
            (Fit::Bare, HAIR_BUDGET, FRINGE_BUDGET),
        ] {
            for (k, (name, p)) in named(fit).into_iter().enumerate() {
                let t = p.triangles();
                eprintln!("{name} {fit:?}: {t}");
                if name == rider::opt::HAIR_FRINGE {
                    if !(20..=fringe_cap).contains(&t) {
                        over.push(format!("{name} {fit:?}: {t}"));
                    }
                    continue;
                }
                if !(100..=cap).contains(&t) {
                    over.push(format!("{name} {fit:?}: {t}"));
                }
                let piece = &pieces()[usize::from(fit == Fit::Bare)][k];
                let split = piece.parts.triangles()
                    + piece
                        .chains
                        .iter()
                        .flat_map(|c| &c.segments)
                        .map(Parts::triangles)
                        .sum::<usize>();
                assert_eq!(split, t, "{name} {fit:?}");
            }
        }
        assert!(over.is_empty(), "{over:#?}");
    }

    /// No clipping under a helmet: no edge of any piece crosses any of
    /// the four helmets' shells, retention bands or straps (one piece is
    /// worn under each) – the fringe included, and the hair ties (4S F4).
    #[test]
    fn no_hair_through_any_helmet() {
        let h = Helmets::get();
        let mut clips = Vec::new();
        for (name, p) in named(Fit::Helmet) {
            let s = shape(p);
            // (Where the hair has thinned out the shell lies on the skin:
            // a helmet part that dips into the skin – the retention
            // band's ends behind the ears – crosses the skin, not hair.)
            let hits: Vec<(Vec3, Vec3, f32)> = s
                .indices
                .chunks(3)
                .flat_map(|t| [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])])
                .filter(|(a, b)| {
                    (s.colors[*a as usize][0] > 0.0 || s.colors[*b as usize][0] > 0.0)
                        && h.crossed(s.positions[*a as usize], s.positions[*b as usize])
                })
                .map(|(a, b)| {
                    (
                        s.positions[a as usize] - rider::skull_centre(),
                        s.positions[b as usize] - rider::skull_centre(),
                        s.colors[a as usize][0],
                    )
                })
                .collect();
            if !hits.is_empty() {
                clips.push(format!(
                    "{name}: {} edges, at {:?}",
                    hits.len(),
                    &hits[..hits.len().min(4)]
                ));
            }
        }
        for (name, p) in named(Fit::Helmet) {
            for (slot, s) in p.shapes().filter(|(s, _)| *s == TIE_SLOT) {
                let n = s
                    .indices
                    .chunks(3)
                    .flat_map(|t| [(t[0], t[1]), (t[1], t[2])])
                    .filter(|(a, b)| h.crossed(s.positions[*a as usize], s.positions[*b as usize]))
                    .count();
                if n > 0 {
                    clips.push(format!("{name} {slot}: {n} edges"));
                }
            }
        }
        assert!(clips.is_empty(), "{clips:#?}");
    }

    /// Where segment `j` of `chain` is with the joints turned `a` (each
    /// relative to the one above).
    fn swung(chain: &Chain, a: &[glam::Vec2; SWING_SEGMENTS], j: usize, v: Vec3) -> Vec3 {
        let mut p = v;
        for k in (0..=j).rev() {
            let r = crate::hair_swing::rotation(a[k]);
            p = chain.joints[k] + r * (p - chain.joints[k]);
        }
        p
    }

    /// The ponytails and braids swing (4S F4): exactly the styles that
    /// `ocw_core::character::hair_swings` names have chains, under a
    /// helmet and bare, each with its joints going down the lock; at
    /// every corner of the swing's range (`hair_swing::corners`: the
    /// whole lock at its limits back, forward and to both sides) no edge
    /// of a swung segment – hair or tie – crosses any of the four
    /// helmets, none passes into the head, and the lock stays behind the
    /// neck's middle (it never swings into the rider's neck or back).
    #[test]
    fn the_swinging_locks_stay_clear_of_the_helmets_and_the_head() {
        let h = Helmets::get();
        let head = Head::get();
        let mut bad = Vec::new();
        for (fi, fit) in [Fit::Helmet, Fit::Bare].into_iter().enumerate() {
            for (k, name) in PIECES.iter().enumerate() {
                let style = if k < 5 { k as u8 } else { k as u8 + 1 };
                let piece = &pieces()[fi][k];
                assert_eq!(
                    !piece.chains.is_empty(),
                    ocw_core::character::hair_swings(style),
                    "{name} {fit:?}"
                );
                for chain in &piece.chains {
                    assert!(
                        chain.joints.windows(2).all(|w| w[1].y < w[0].y),
                        "{name}: the joints go down the lock"
                    );
                    assert!(chain.segments.iter().all(|s| s.triangles() > 0), "{name}");
                    assert!(chain.reach > 0.0 && chain.reach <= 1.0);
                    assert_eq!(chain.reach, swing_reach(name), "{name}");
                    for a in crate::hair_swing::corners() {
                        let a = a.map(|x| x * chain.reach);
                        for (j, seg) in chain.segments.iter().enumerate() {
                            for (slot, s) in seg.shapes() {
                                let at: Vec<Vec3> = s
                                    .positions
                                    .iter()
                                    .map(|v| swung(chain, &a, j, *v))
                                    .collect();
                                for t in s.indices.chunks(3) {
                                    for (x, y) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                                        let (p, q) = (at[x as usize], at[y as usize]);
                                        if fit == Fit::Helmet && h.crossed(p, q) {
                                            bad.push(format!("{name} {slot} at {a:?}: helmet"));
                                        }
                                    }
                                }
                                for p in &at {
                                    let q = *p - head.skull;
                                    if q.y > -0.075 && q.length() < head.mesh(q.normalize(), true) {
                                        bad.push(format!(
                                            "{name} {fit:?} {slot} at {a:?}: in the head"
                                        ));
                                    }
                                    if q.y < -0.06 && q.z < 0.02 {
                                        bad.push(format!(
                                            "{name} {fit:?} {slot} at {a:?}: at the neck {q}"
                                        ));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        bad.dedup();
        assert!(bad.is_empty(), "{:#?}", &bad[..bad.len().min(12)]);
    }

    /// Where a piece has hair (density over a third at both ends of an
    /// edge) it never passes through the head – skull, face, ears – nor
    /// the neck of the heaviest build; and no dense vertex lies under the
    /// skin.
    #[test]
    fn no_hair_through_the_head_ears_or_neck() {
        let head = Head::get();
        let through = |tris: &[[Vec3; 3]], a: Vec3, b: Vec3| {
            let d = b - a;
            let len = d.length();
            len > 1e-9
                && tris.iter().any(|t| {
                    ray_triangle(a, d / len, t).is_some_and(|k| k > 1e-5 && k < len - 1e-5)
                })
        };
        // (The head's own surfaces: the neck bends on its own joint, so
        // where the nape's hair lies on it in the rest pose says little.)
        let crosses = |a: Vec3, b: Vec3, _full: bool| through(&head.own, a, b);
        let mut bad = Vec::new();
        for fit in [Fit::Helmet, Fit::Bare] {
            for (name, p) in named(fit) {
                let s = shape(p);
                let dense = |i: u32| s.colors[i as usize][0] > 0.33;
                let mut n = 0;
                let mut at = Vec::new();
                for t in s.indices.chunks(3) {
                    for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                        let full = s.colors[a as usize][0] > 0.7 && s.colors[b as usize][0] > 0.7;
                        if dense(a)
                            && dense(b)
                            && crosses(s.positions[a as usize], s.positions[b as usize], full)
                        {
                            n += 1;
                            at.push(s.positions[a as usize] - head.skull);
                        }
                    }
                }
                let unders: Vec<Vec3> = s
                    .positions
                    .iter()
                    .zip(&s.colors)
                    .filter(|(p, c)| {
                        c[0] > 0.33 && {
                            let q = **p - head.skull;
                            q.length() < head.mesh(q.normalize(), true) - 0.0008
                                // (Above the neck, which bends on its own.)
                                && q.y > -0.075
                        }
                    })
                    .map(|(p, _)| *p - head.skull)
                    .collect();
                let under = unders.len();
                if n + under > 0 {
                    bad.push(format!(
                        "{name} {fit:?}: {n} edges through the skin {:?}, {under} dense vertices under it {:?}",
                        &at[..at.len().min(3)],
                        &unders[..under.min(3)]
                    ));
                }
            }
        }
        assert!(bad.is_empty(), "{bad:#?}");
    }

    /// The hairline thins into the skin: on every scalp the vertices at
    /// the shell's open edge are bare (density 0) and lie in or under the
    /// skin; the open edges of what hangs from it (the long hair's top)
    /// lie under the scalp's hair.
    #[test]
    fn the_hairline_fades_into_the_skin() {
        let head = Head::get();
        for fit in [Fit::Helmet, Fit::Bare] {
            for (name, p) in named(fit) {
                let s = shape(p);
                // (Welded by position: the ends of the long hair join its
                // surfaces with vertices of their own.)
                let key = |i: u32| {
                    let p = s.positions[i as usize] * 1e5;
                    (p.x.round() as i64, p.y.round() as i64, p.z.round() as i64)
                };
                let mut first: std::collections::HashMap<(i64, i64, i64), u32> = Default::default();
                let weld: Vec<u32> = (0..s.positions.len() as u32)
                    .map(|i| *first.entry(key(i)).or_insert(i))
                    .collect();
                let mut edges: std::collections::HashMap<(u32, u32), u32> = Default::default();
                for t in s.indices.chunks(3) {
                    for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                        let (a, b) = (weld[a as usize], weld[b as usize]);
                        if a != b {
                            *edges.entry((a.min(b), a.max(b))).or_default() += 1;
                        }
                    }
                }
                let open: std::collections::BTreeSet<u32> = edges
                    .iter()
                    .filter(|(_, n)| **n == 1)
                    .flat_map(|((a, b), _)| [*a, *b])
                    .collect();
                assert!(!open.is_empty() || name == rider::opt::HAIR_ROWS, "{name}");
                // The dense triangles' reach along rays from the skull.
                let dense_tris: Vec<[Vec3; 3]> = s
                    .indices
                    .chunks(3)
                    .filter(|t| t.iter().all(|i| s.colors[*i as usize][0] > 0.5))
                    .map(|t| [0, 1, 2].map(|j| s.positions[t[j] as usize]))
                    .collect();
                for i in open {
                    let (pos, c) = (s.positions[i as usize], s.colors[i as usize]);
                    let q = pos - head.skull;
                    if c[0] == 0.0 {
                        let skin = head
                            .mesh(q.normalize(), false)
                            .min(head.mesh(q.normalize(), true));
                        // Below the ears a bare edge turns with the head.
                        // A slim or turned neck cannot cover it.
                        if q.y < -0.07 && q.z > 0.0 {
                            let radius =
                                crate::mesh::ray_last_hit(head.skull, q.normalize(), &head.own)
                                    .expect("the skull");
                            assert!(
                                q.length() < radius,
                                "{name} {fit:?}: bare nape outside the head at {q}"
                            );
                        }
                        assert!(
                            q.length() < skin + 0.0006,
                            "{name} {fit:?}: a bare edge {:.1} mm over the skin at {q}",
                            (q.length() - skin) * 1e3
                        );
                    } else {
                        let d = q.normalize();
                        let covered = dense_tris.iter().any(|t| {
                            ray_triangle(head.skull, d, t).is_some_and(|r| r > q.length() + 1e-4)
                        });
                        assert!(covered, "{name} {fit:?}: an open dense edge at {q}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_hairline_runs_round_the_ears() {
        // Over the ear's top (crown frame: azimuth 89 … 102°, its top at
        // a polar angle of 89°) the hair ends above it.
        for th in [90.0f32, 95.0, 100.0] {
            assert!(hairline(th) < 87.0, "{th}: {}", hairline(th));
        }
        // The sideburn in front of the ear reaches down past its middle.
        assert!(hairline(110.0) > 100.0);
        // The nape is lower than the forehead.
        assert!(hairline(0.0) > hairline(180.0) + 40.0);
    }

    /// The style index of piece `k` (bald has none).
    fn style_of(k: usize) -> u8 {
        if k < 5 { k as u8 } else { k as u8 + 1 }
    }

    /// Every piece carries the thinning rank (4N Q36, `TEXCOORD_0`'s
    /// `u`) on every vertex, under a helmet and bare: on the styles that
    /// thin, both the receding hairline (rank < 0) and the crown
    /// (rank > 0); on the afro, the locs and the cornrows none – as
    /// `ocw_core::character::hairline_applies` says. What hangs from the
    /// head (tails, buns, braids, the long hair's curtain) never thins.
    #[test]
    fn every_piece_carries_the_thinning_rank() {
        for fit in [Fit::Helmet, Fit::Bare] {
            for (k, name) in PIECES.iter().enumerate() {
                let p = style_parts(k, fit);
                let s = shape(&p);
                let u = s.uv_list();
                assert_eq!(u.len(), s.positions.len(), "{name}");
                assert!(
                    u.iter()
                        .all(|r| (-1.0..=1.0).contains(&r[0]) && r[1] == 0.0)
                );
                let thins = ocw_core::character::hairline_applies(style_of(k));
                let front = u.iter().filter(|r| r[0] < -0.5).count();
                // The whorl: its middle and the ring round it.
                let crown = u.iter().filter(|r| r[0] > 0.3).count();
                let middle = u.iter().any(|r| r[0] > 0.6);
                if thins {
                    assert!(
                        front >= 6 && crown >= 6 && middle,
                        "{name} {fit:?}: {front} / {crown}"
                    );
                } else {
                    assert!(u.iter().all(|r| r[0] == 0.0), "{name}");
                }
                // Behind the face and below the head's widest line (the
                // curtain, tails, buns, braids, the nape) nothing thins.
                let skull = Head::get().skull;
                for (pos, r) in s.positions.iter().zip(&u) {
                    if pos.y < skull.y - 0.03 && pos.z > skull.z {
                        assert_eq!(r[0], 0.0, "{name}: {pos}");
                    }
                }
            }
        }
    }

    /// The thinning stays inside the hairline: it only takes hair away
    /// (never past the natural hairline, which is already bare), never at
    /// the back, round the ears or at the sideburns; the receded hairline
    /// is an M – the temples further back than the forelock –; the crown's
    /// whorl stays on the crown; and between the two a band of full hair
    /// stays even with both (no cell of a piece spans both).
    #[test]
    fn the_thinning_stays_inside_the_hairline() {
        for a in (0..=180).step_by(3) {
            for p in (0..=140).step_by(2) {
                let (th, ph) = ((a as f32).to_radians(), (p as f32).to_radians());
                let (r, c) = (recede_keep(th, ph), crown_keep(th, ph));
                assert!((0.0..=1.0).contains(&r) && (0.0..=1.0).contains(&c));
                assert!(r > 0.999 || c > 0.999, "{a} {p}: both thin");
                // The back, round the ears, the sideburns: untouched.
                if a <= 112 {
                    assert_eq!(r, 1.0, "{a} {p}");
                }
                if p > 40 {
                    assert!(c > 0.999, "the crown's whorl at {a} {p}");
                }
                // Only hair is taken, never added.
                let full = natural(th, ph, 5.5);
                let k = kept(rank(th, ph), (1.0, 1.0));
                assert!(full * k <= full + 1e-6);
                // One number carries both.
                assert!((k - r * c).abs() < 1e-5, "{a} {p}");
            }
        }
        let line = |a: f32| hairline(a) - recede_depth(a);
        assert!(line(140.0) < line(180.0) - 8.0, "the temples further back");
        assert!(line(180.0) < hairline(180.0) - 5.0, "the front too");
        assert!(line(100.0) == hairline(100.0), "not over the ears");
        // The whorl: thinnest in its middle, never bald.
        assert!((crown_keep(0.0, 0.0) - CROWN_KEEP).abs() < 1e-6);
        for fit in [Fit::Helmet, Fit::Bare] {
            for (k, name) in PIECES.iter().enumerate() {
                let p = style_parts(k, fit);
                let s = shape(&p);
                let u = s.uv_list();
                for t in s.indices.chunks(3) {
                    let (lo, hi) = t
                        .iter()
                        .map(|i| u[*i as usize][0])
                        .fold((0.0f32, 0.0f32), |(l, h), x| (l.min(x), h.max(x)));
                    assert!(lo > -0.02 || hi < 0.02, "{name}: a cell spans both");
                }
            }
        }
        // The shown share at full thinning: (receding, crown).
        assert_eq!(kept(-1.0, (1.0, 0.0)), 0.0);
        assert_eq!(kept(-1.0, (0.0, 1.0)), 1.0);
        assert!((kept(0.8, (0.0, 1.0)) - 0.2).abs() < 1e-6);
        assert_eq!(kept(0.0, (1.0, 1.0)), 1.0);
    }
}

/// The far model's hair (`Detail::Low`): the first generated shapes,
/// unchanged – a few dozen triangles a style; the bikes' baked far rider
/// wears the default one ([`far::PIECES`] puts the old pieces of each
/// style into its one node).
pub mod far {
    use std::f32::consts::PI;

    use glam::{Quat, Vec3};

    use crate::mesh::Parts;
    use crate::rider::Detail;

    /// Each piece's old shapes and how much fuller each is bare (the old
    /// bare-head scale about the skull's centre).
    pub const PIECES: [&[(&str, f32)]; 28] = [
        &[("cap", 1.08)],
        &[("buzz", 1.02)],
        &[("cap", 1.08), ("long", 1.05)],
        &[("cap", 1.08), ("tail", 1.03)],
        &[("cap", 1.08), ("bun", 1.04)],
        &[("shaved", 1.01)],
        &[("buzz", 1.02), ("fringe", 1.07)],
        &[("cap", 1.08), ("textured", 1.13)],
        &[("cap", 1.08), ("side_part", 1.09)],
        &[("cap", 1.08), ("curls", 1.16)],
        &[("cap", 1.08), ("afro", 1.38)],
        &[("cap", 1.08), ("fringe", 1.07), ("textured", 1.13)],
        &[("cap", 1.08), ("mid", 1.08)],
        &[("cap", 1.08), ("long_curly", 1.11)],
        &[("cap", 1.08), ("tail_low", 1.03)],
        &[("cap", 1.08), ("braid", 1.03)],
        &[("cap", 1.08), ("braids", 1.03)],
        &[("cap", 1.08), ("bun_low", 1.04)],
        &[("cap", 1.08), ("locs", 1.07)],
        &[("buzz", 1.02), ("rows", 1.02)],
        // 4S F4: the French braid, the boxer braids, the messy and the
        // braided bun, half-up, bob, long bob, long wavy.
        &[("cap", 1.08), ("braid", 1.03)],
        &[("cap", 1.08), ("braids", 1.03)],
        &[("cap", 1.08), ("bun", 1.06)],
        &[("cap", 1.08), ("bun", 1.04)],
        &[("cap", 1.08), ("mid", 1.08)],
        &[("cap", 1.08), ("mid", 1.0)],
        &[("cap", 1.08), ("mid", 1.06)],
        &[("cap", 1.08), ("long", 1.07)],
    ];

    /// The fringe's far shape (4S F4): the first generated fringe.
    pub fn fringe(p: &mut Parts, skull: Vec3, detail: Detail, bare: bool) {
        let from = p.slot("hair").positions.len();
        shape(p, "fringe", skull, detail);
        if bare {
            for v in &mut p.slot("hair").positions[from..] {
                *v = skull + (*v - skull) * 1.07;
            }
        }
    }

    /// Piece `k`'s far shapes (`bare`: each old shape scaled as the old
    /// bare-head pieces were).
    pub fn piece(p: &mut Parts, k: usize, skull: Vec3, detail: Detail, bare: bool) {
        for (old, scale) in PIECES[k] {
            let from = p.slot("hair").positions.len();
            shape(p, old, skull, detail);
            if bare {
                for v in &mut p.slot("hair").positions[from..] {
                    *v = skull + (*v - skull) * *scale;
                }
            }
        }
    }

    /// One of the first generated hair shapes (spec 4C, 4N N5).
    fn shape(p: &mut Parts, old: &str, skull: Vec3, detail: Detail) {
        let hi = detail == Detail::High;
        let n = detail.sides();
        let bands = |h: u32, l: u32| if hi { h } else { l };
        let hb = if hi { 6 } else { 3 };
        let round = |a: f32, y: f32, k: f32| {
            skull + Vec3::new(0.079 * k * a.sin(), y, 0.012 + 0.087 * k * a.cos())
        };
        let bumps = |p: &mut Parts, at: &[Vec3], r: f32| {
            for c in at {
                p.slot("hair")
                    .ellipsoid(*c, Vec3::splat(r), Quat::IDENTITY, 3, 4);
            }
        };
        let braid = |p: &mut Parts, top: Vec3, bottom: Vec3, beads: u32| {
            for k in 0..beads {
                let t = k as f32 / (beads - 1) as f32;
                p.slot("hair").ellipsoid(
                    top + (bottom - top) * t,
                    Vec3::new(0.017, 0.022, 0.015) * (1.0 - 0.35 * t),
                    Quat::IDENTITY,
                    3,
                    4,
                );
            }
        };
        let beads = if hi { 4 } else { 3 };
        match old {
            "cap" => p.slot("hair").ellipsoid(
                skull + Vec3::new(0.0, 0.0, 0.02),
                Vec3::new(0.081, 0.1, 0.09),
                Quat::from_rotation_x(-0.2),
                hb,
                n,
            ),
            "buzz" => p.slot("hair").ellipsoid(
                skull + Vec3::new(0.0, 0.006, 0.012),
                Vec3::new(0.0795, 0.1, 0.088),
                Quat::from_rotation_x(-0.2),
                hb,
                n,
            ),
            "long" => p.slot("hair").ellipsoid(
                skull + Vec3::new(0.0, -0.1, 0.062),
                Vec3::new(0.083, 0.13, 0.04),
                Quat::from_rotation_x(0.12),
                if hi { 5 } else { 3 },
                n,
            ),
            "tail" => p.slot("hair").sweep(
                &[
                    skull + Vec3::new(0.0, -0.02, 0.084),
                    skull + Vec3::new(0.0, -0.07, 0.112),
                    skull + Vec3::new(0.0, -0.165, 0.122),
                ],
                &[0.022, 0.024, 0.01],
                if hi { 6 } else { 4 },
                true,
            ),
            "bun" => p.slot("hair").ellipsoid(
                skull + Vec3::new(0.0, 0.045, 0.095),
                Vec3::new(0.042, 0.038, 0.04),
                Quat::IDENTITY,
                if hi { 4 } else { 3 },
                n,
            ),
            "shaved" => p.slot("hair").ellipsoid(
                skull + Vec3::new(0.0, 0.004, 0.01),
                Vec3::new(0.0788, 0.0995, 0.0868),
                Quat::from_rotation_x(-0.2),
                bands(4, 3),
                n,
            ),
            "fringe" => p.slot("hair").ellipsoid(
                skull + Vec3::new(0.0, 0.03, -0.083),
                Vec3::new(0.05, 0.014, 0.014),
                Quat::from_rotation_x(0.35),
                bands(3, 3),
                n,
            ),
            "textured" => {
                let at: Vec<Vec3> = (0..4)
                    .map(|k| {
                        round(
                            (k as f32 - 1.5) * 0.6,
                            -0.035 - 0.006 * ((k % 2) as f32),
                            0.98,
                        )
                    })
                    .collect();
                bumps(p, &at, 0.014);
            }
            "side_part" => p.slot("hair").ellipsoid(
                skull + Vec3::new(-0.07, 0.0, -0.045),
                Vec3::new(0.014, 0.03, 0.034),
                Quat::from_rotation_z(0.25),
                bands(3, 3),
                n,
            ),
            "curls" => {
                let mut at: Vec<Vec3> = (0..5)
                    .map(|k| round((k as f32 - 2.0) * 0.5, -0.05, 0.92))
                    .collect();
                at.extend((0..3).map(|k| round((k as f32 - 1.0) * 0.7, -0.072, 0.9)));
                bumps(p, &at, 0.015);
            }
            "afro" => {
                p.slot("hair").ellipsoid(
                    skull + Vec3::new(0.0, -0.062, 0.03),
                    Vec3::new(0.086, 0.05, 0.088),
                    Quat::IDENTITY,
                    bands(4, 3),
                    n,
                );
                let at: Vec<Vec3> = (0..4)
                    .map(|k| round((k as f32 - 1.5) * 0.7, -0.085, 1.0))
                    .collect();
                bumps(p, &at, 0.022);
            }
            "mid" => p.slot("hair").ellipsoid(
                skull + Vec3::new(0.0, -0.07, 0.03),
                Vec3::new(0.086, 0.075, 0.072),
                Quat::from_rotation_x(0.1),
                bands(4, 3),
                n,
            ),
            "long_curly" => {
                p.slot("hair").ellipsoid(
                    skull + Vec3::new(0.0, -0.11, 0.064),
                    Vec3::new(0.09, 0.13, 0.045),
                    Quat::from_rotation_x(0.12),
                    bands(4, 3),
                    n,
                );
                let at: Vec<Vec3> = (0..3)
                    .map(|k| {
                        let a = (k as f32 - 1.0) * 0.7;
                        let y = -0.08 - 0.035 * k as f32;
                        skull + Vec3::new(0.075 * a.sin(), y, 0.075 + 0.025 * a.cos())
                    })
                    .collect();
                bumps(p, &at, 0.02);
            }
            "tail_low" => p.slot("hair").sweep(
                &[
                    skull + Vec3::new(0.0, -0.075, 0.088),
                    skull + Vec3::new(0.0, -0.12, 0.112),
                    skull + Vec3::new(0.0, -0.215, 0.118),
                ],
                &[0.022, 0.022, 0.009],
                bands(6, 4),
                true,
            ),
            "braid" => braid(
                p,
                skull + Vec3::new(0.0, -0.07, 0.095),
                skull + Vec3::new(0.0, -0.25, 0.11),
                beads,
            ),
            "braids" => {
                for s in [-1.0f32, 1.0] {
                    braid(
                        p,
                        skull + Vec3::new(s * 0.055, -0.07, 0.07),
                        skull + Vec3::new(s * 0.075, -0.24, 0.085),
                        beads,
                    );
                }
            }
            "bun_low" => p.slot("hair").ellipsoid(
                skull + Vec3::new(0.0, -0.075, 0.105),
                Vec3::new(0.04, 0.034, 0.034),
                Quat::IDENTITY,
                bands(4, 3),
                n,
            ),
            "locs" => {
                let tie = skull + Vec3::new(0.0, -0.065, 0.1);
                for k in 0..4 {
                    let a = (k as f32 - 1.5) * 0.55;
                    p.slot("hair")
                        .tube(round(a, -0.04, 1.0), tie, 0.007, 0.009, 4, false);
                }
                for k in 0..3 {
                    let x = (k as f32 - 1.0) * 0.014;
                    p.slot("hair").tube(
                        tie + Vec3::new(x, 0.0, 0.0),
                        tie + Vec3::new(1.4 * x, -0.17, 0.02),
                        0.008,
                        0.006,
                        4,
                        true,
                    );
                }
            }
            _ => {
                // "rows": cornrows from the hairline to the nape.
                for k in 0..2 {
                    let x = (k as f32 - 0.5) * 0.034;
                    let side = (1.0 - (x / 0.08).powi(2)).max(0.0).sqrt();
                    let path: Vec<Vec3> = (0..7)
                        .map(|j| {
                            let t = -0.35 * PI + j as f32 / 6.0 * 1.25 * PI;
                            let r = Vec3::new(0.0, 0.1, 0.088) * 1.012;
                            skull
                                + Vec3::new(0.0, 0.006, 0.012)
                                + Vec3::new(x, r.y * t.cos() * side, r.z * t.sin() * side)
                        })
                        .collect();
                    let radii = vec![0.0045; path.len()];
                    p.slot("hair").sweep(&path, &radii, 3, false);
                }
            }
        }
    }
}
