//! The rider's face on the near model (spec 14 Phase 4, 4N *Faces*; the
//! user, 2026-11-28: "the beards, lips and eyes of riders do look not so
//! realistic"): one sculpted skin over the front of the head – forehead,
//! brow ridge, eye sockets, nose, cheeks, the mound of the lips, chin and
//! the underside of the jaw – instead of ellipsoids stuck on the skull;
//! eyes with a white, an iris in the rider's eye colour, a pupil, a glint,
//! lids and a lash line; lips with a cupid's bow lying in that skin; and
//! eyebrows, moustaches and beards as thin shells on the skin that carry
//! the hair's density per vertex, so the renderer thins them into the skin
//! at their edges (`ocw-render`'s `gear.wesl`, `KIND_HAIR`).
//!
//! **The skin** ([`Face`]) is a grid of rays from the head's axis: each
//! vertex lies where its ray leaves a smooth union of rounded forms (the
//! [`forms`]), blended towards the skull and the neck as drawn at the
//! grid's rim, where it ends just under them – so the head's ellipsoid,
//! the hair and the helmets fitted to it stay as they are and the face
//! has no open edge. Everything else is placed on this grid's surface
//! ([`Face::surface`], [`Face::on`]), so nothing floats or sinks.
//!
//! Vertex colours (`COLOR_0`): on skin, eyes and lips a shade the paint
//! colour is multiplied with (the lid's shadow on the eye, the pupil and
//! the iris' dark rim, the line between the lips); on `hair` and
//! `facial_hair` red holds the density, green the shade of the skin
//! beneath it, and the space above the density in blue the cheek's
//! warmth (`hair_rgba`).
//!
//! **Face shapes** (4N Q35 (b)): five sets of forms – *Classic*, *Fine*,
//! *Square*, *Round*, *Long* ([`CASTS`], the order of
//! `ocw_core::character::FACES`) – on the same grid, so every eye, lip,
//! brow, line, beard and moustache is built on each shape's own surface
//! by the same code and fits by itself. Where the hair lies on the head's
//! skin (the temples, the sideburns, the forehead's top) every shape is
//! the Classic face, and under the jaw, where the helmets' straps and
//! buckle run, no shape stands out of it ([`Cast`], `keep`, `under_straps`):
//! the hair pieces and the helmets fitted to the Classic face fit every
//! shape. Each shape's parts are their own model files (`wear/face-<id>`,
//! `wear/beard-<style>-<id>`, …; `crate::rider_split`), so a rider wears
//! one shape's triangles.
//!
//! **The female-to-male slider** (4S F3): every shape has a female end
//! ([`Cast::feminine`]: a softer, narrower jaw and chin, a smaller brow
//! ridge, higher cheekbones, fuller lips, a finer nose; with
//! [`Measures`]' larger eyes, eyelashes and thinner, arched brows), built
//! by the same code on the same grid with the same triangles – so the
//! face file's parts carry it as one morph target ([`Set::target`],
//! `Primitive::targets`, N8), the beards too (their cells are chosen on the
//! male end, [`beard`]). The male end is the face as drawn before.
//! **Make-up** (4S F3): the lips' colour is the renderer's; the eyeliner
//! is a node of its own ([`Set::liner`]), shown when chosen.
//!
//! **Blinking** (4N Q33 (b)): per eye an upper lid of its own
//! ([`Set::lids`], nodes `face_lid_l` / `face_lid_r`) – a shell on the
//! eye's sphere just inside the lids' skin, built closed over the eye and
//! turned up about the eye's centre by [`LID_OPEN`] into the head at rest;
//! the renderer turns it down for a blink (`crate::mouth::Blink`).
//!
//! Everything here is a pure function of constants: the same bytes on
//! every machine.

use crate::stable::Stable;
use std::f32::consts::PI;
use std::sync::OnceLock;

use glam::{Quat, Vec3};

use crate::mesh::{Parts, Shape, ray_last_hit};
use crate::rider::{self, Detail};

/// One rounded form of the head: an ellipsoid joined to the others with
/// a fillet of `k` (m).
#[derive(Debug, Clone, Copy)]
struct Blob {
    c: Vec3,
    r: Vec3,
    rot: Quat,
    k: f32,
}

/// The polynomial smooth minimum: `min(a, b)` with a fillet of `k`.
fn smin(a: f32, b: f32, k: f32) -> f32 {
    let h = (k - (a - b).abs()).max(0.0) / k;
    a.min(b) - h * h * k * 0.25
}

impl Blob {
    /// About the distance from `p` to the ellipsoid (negative inside).
    fn distance(&self, p: Vec3) -> f32 {
        let q = self.rot.inverse() * (p - self.c);
        let k0 = (q / self.r).length();
        let k1 = (q / (self.r * self.r)).length();
        if k1 < 1e-9 {
            return -self.r.min_element();
        }
        k0 * (k0 - 1.0) / k1
    }
}

/// One face shape's forms where they differ from Classic's (4N Q35 (b);
/// m, from the skull's centre).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cast {
    /// Its id (files, nodes, the console) and name.
    pub id: &'static str,
    /// The middle of the face (the upper jaw and the cheeks): radii.
    mid: [f32; 3],
    /// The lower jaw's half width (Classic: `rider::face::JAW`'s).
    jaw_x: f32,
    /// The chin: centre and radii.
    chin: ([f32; 3], [f32; 3]),
    /// The jaw's angles either side (a square jaw): centre and radii.
    angle: Option<([f32; 3], [f32; 3])>,
    /// The brow ridge: how far further forward (m) and its half height.
    brow: (f32, f32),
    /// The cheekbones: centre, radii and fillet.
    cheek: ([f32; 3], [f32; 3], f32),
    /// The nose: the size of its tip and wings (1: Classic's), the
    /// bridge's half width and how much lower its tip lies (m).
    nose: (f32, f32, f32),
    /// The lips' fullness (1: Classic's) and the mouth's half width.
    lips: f32,
    mouth_half: f32,
}

/// The face shapes, in the order of `ocw_core::character::FACES`.
pub const CASTS: [Cast; 7] = [
    // The face of v7.30.
    Cast {
        id: "classic",
        mid: [0.066, 0.060, 0.068],
        jaw_x: 0.044,
        chin: ([0.0, -0.083, -0.083], [0.021, 0.0135, 0.015]),
        angle: None,
        brow: (0.0, 0.009),
        cheek: ([0.045, -0.012, -0.060], [0.019, 0.016, 0.017], 0.016),
        nose: (1.0, 0.0054, 0.0),
        lips: 1.0,
        mouth_half: at::MOUTH_HALF_WIDTH,
    },
    // A narrower jaw and chin, fuller lips, a smaller, finer nose, the
    // cheekbones a little higher.
    Cast {
        id: "fine",
        mid: [0.0610, 0.059, 0.067],
        jaw_x: 0.0365,
        chin: ([0.0, -0.0825, -0.0838], [0.0150, 0.0122, 0.0140]),
        angle: None,
        brow: (0.0, 0.0080),
        cheek: ([0.0435, -0.009, -0.061], [0.0175, 0.0145, 0.0165], 0.013),
        nose: (0.84, 0.0046, -0.0012),
        lips: 1.28,
        mouth_half: 0.0243,
    },
    // A square jaw with its angles, a broad chin, a strong brow, a
    // straight nose, thinner lips.
    Cast {
        id: "square",
        mid: [0.068, 0.060, 0.068],
        jaw_x: 0.049,
        chin: ([0.0, -0.0835, -0.083], [0.0275, 0.0138, 0.0152]),
        angle: Some(([0.0465, -0.067, -0.046], [0.016, 0.016, 0.024])),
        brow: (0.0018, 0.0112),
        cheek: ([0.047, -0.012, -0.0595], [0.019, 0.016, 0.017], 0.014),
        nose: (1.05, 0.0063, 0.0006),
        lips: 0.86,
        mouth_half: 0.0262,
    },
    // Full, low cheeks, a broad soft jaw, a small round chin, a short
    // nose with a round tip, a soft brow.
    Cast {
        id: "round",
        mid: [0.071, 0.063, 0.069],
        jaw_x: 0.0485,
        chin: ([0.0, -0.081, -0.0805], [0.0225, 0.0118, 0.0128]),
        angle: None,
        brow: (0.0, 0.0082),
        cheek: ([0.046, -0.022, -0.062], [0.0235, 0.0205, 0.0195], 0.024),
        nose: (1.07, 0.0059, -0.0016),
        lips: 1.06,
        mouth_half: 0.0250,
    },
    // Narrow cheeks with high cheekbones, a narrow jaw, a long nose, a
    // tall, forward chin.
    Cast {
        id: "long",
        mid: [0.0600, 0.063, 0.067],
        jaw_x: 0.0395,
        chin: ([0.0, -0.0880, -0.0860], [0.0185, 0.0170, 0.0152]),
        angle: None,
        brow: (0.0006, 0.0092),
        cheek: ([0.0425, -0.006, -0.0615], [0.0168, 0.0148, 0.016], 0.013),
        nose: (1.0, 0.0051, 0.0024),
        lips: 0.95,
        mouth_half: 0.0250,
    },
    // Oval (4S F3): balanced – a little narrower than Classic, a gently
    // rounded jaw and chin, the cheekbones a little high, a medium nose.
    Cast {
        id: "oval",
        mid: [0.0635, 0.0615, 0.0675],
        jaw_x: 0.0412,
        chin: ([0.0, -0.0838, -0.0836], [0.0180, 0.0132, 0.0146]),
        angle: None,
        brow: (0.0, 0.0086),
        cheek: ([0.0445, -0.009, -0.0605], [0.0182, 0.0152, 0.0168], 0.015),
        nose: (0.95, 0.0051, 0.0004),
        lips: 1.08,
        mouth_half: 0.0250,
    },
    // Heart (4S F3): wide cheekbones and a broad brow, the jaw tapering to
    // a narrow, pointed chin.
    Cast {
        id: "heart",
        mid: [0.0632, 0.0600, 0.0680],
        jaw_x: 0.0356,
        chin: ([0.0, -0.0848, -0.0848], [0.0128, 0.0130, 0.0146]),
        angle: None,
        brow: (0.0010, 0.0098),
        cheek: ([0.0478, -0.0105, -0.0605], [0.0206, 0.0158, 0.0176], 0.016),
        nose: (0.96, 0.0052, 0.0),
        lips: 1.0,
        mouth_half: 0.0248,
    },
];

impl Cast {
    /// This shape's female end (4S F3): the jaw softer and narrower (its
    /// angles rounded off), the chin narrower, smaller and a little higher,
    /// the brow ridge smaller and further back, the cheekbones higher and
    /// a little fuller forward, the middle of the face narrower, the nose
    /// finer (smaller tip and wings, a narrower bridge, the tip higher),
    /// the lips fuller and the mouth a little narrower. Where the hair and
    /// the straps lie the face still keeps to Classic's ([`keep`],
    /// [`under_straps`]), so hair, helmets and glasses fit either end.
    pub fn feminine(&self) -> Cast {
        let (cc, cr) = self.chin;
        let (bc, br, bk) = self.cheek;
        Cast {
            id: self.id,
            mid: [
                self.mid[0] * 0.955,
                self.mid[1] * 0.985,
                self.mid[2] * 0.985,
            ],
            jaw_x: self.jaw_x * 0.885,
            chin: (
                [cc[0], cc[1] + 0.0022, cc[2] + 0.0012],
                [cr[0] * 0.80, cr[1] * 0.86, cr[2] * 0.90],
            ),
            angle: self.angle.map(|(c, r)| {
                (
                    [c[0] * 0.93, c[1], c[2]],
                    [r[0] * 0.62, r[1] * 0.62, r[2] * 0.7],
                )
            }),
            brow: (self.brow.0 - 0.0009, self.brow.1 * 0.8),
            cheek: (
                [bc[0], bc[1] + 0.005, bc[2] - 0.0008],
                [br[0] * 0.96, br[1] * 0.92, br[2]],
                bk,
            ),
            nose: (self.nose.0 * 0.86, self.nose.1 * 0.82, self.nose.2 - 0.0012),
            lips: self.lips * 1.2,
            mouth_half: self.mouth_half * 0.965,
        }
    }
}

/// The number of face shapes.
pub const SHAPES: usize = CASTS.len();

/// The measures of the face (m, from the skull's centre; x to the side,
/// y up, the face towards −z), for the model, the renderer's camera and
/// the tests. Proportions after the artists' canon and anthropometry
/// (spec 4N *Faces*, *Research*): the head five eyes wide, one eye between
/// the eyes, the nose's wings under the inner corners, the nose's base
/// half-way from the brows to the chin, the mouth a third of the way from
/// the nose to the chin, its corners under the irises' inner edges.
pub mod at {
    /// The pupils (x either side): 63 mm apart.
    pub const EYE: [f32; 2] = [0.0315, 0.005];
    /// The lid opening's half width and how far the upper and the lower
    /// lid's edges are from the pupil at its middle: 29.6 × 9.4 mm, the
    /// upper lid over the iris' top 1.6 mm, the lower at its bottom.
    pub const EYE_HALF_WIDTH: f32 = 0.0148;
    pub const LID_UP: f32 = 0.0042;
    pub const LID_DOWN: f32 = 0.0052;
    /// The iris' and the pupil's radii.
    pub const IRIS: f32 = 0.0058;
    pub const PUPIL: f32 = 0.0019;
    /// The eye's surface: the ball's radius as seen in the lid opening
    /// (flatter than the real 12 mm ball: the corners lie on the lids'
    /// tissue, not on the ball), the lids' thickness over it, how far its
    /// centre is towards the nose from the pupil (the outer corner lies
    /// deeper than the inner) and the front of the lids (z).
    pub const BALL: f32 = 0.0195;
    pub const LID: f32 = 0.0011;
    pub const BALL_IN: f32 = 0.0025;
    pub const LID_FRONT: f32 = -0.0896;
    /// The eyebrows: the arch's height at its inner end.
    pub const BROW_Y: f32 = 0.0265;
    /// Under the nose (the nose's base) and the nose's half width.
    pub const NOSE_BASE_Y: f32 = -0.035;
    pub const NOSE_HALF_WIDTH: f32 = 0.017;
    /// The line between the lips and the mouth's half width (51 mm).
    pub const MOUTH_Y: f32 = -0.056;
    pub const MOUTH_HALF_WIDTH: f32 = 0.0255;
    /// The red of the lips: the upper lip's height at the bow's peaks
    /// and the lower lip's at the middle (1 : 1.45).
    pub const LIP_UP: f32 = 0.0066;
    pub const LIP_DOWN: f32 = 0.0096;
    /// The chin's lowest point.
    pub const CHIN_Y: f32 = -0.097;
}

/// The forms face shape `cast` is the smooth union of (from the skull's
/// centre).
fn forms(s: Vec3, cast: &Cast) -> Vec<Blob> {
    let mut out = Vec::new();
    let mut add = |c: [f32; 3], r: [f32; 3], tilt: f32, k: f32, both: bool| {
        let sides: &[f32] = if both { &[-1.0, 1.0] } else { &[1.0] };
        for side in sides {
            out.push(Blob {
                c: s + Vec3::new(side * c[0], c[1], c[2]),
                r: Vec3::from(r),
                rot: Quat::from_rotation_x(tilt),
                k,
            });
        }
    };
    // The skull as it is (the hair and the helmets are fitted to it).
    add([0.0, 0.0, 0.0], rider::SKULL_RADII, 0.0, 0.01, false);
    // The middle of the face: the upper jaw and the cheeks.
    add([0.0, -0.040, -0.028], cast.mid, 0.0, 0.014, false);
    // The lower jaw – the ellipsoid the helmets' straps and buckles are
    // fitted to ([`rider::face::JAW`]) – and the chin on it.
    let (c, r, tilt) = rider::face::JAW;
    add(c, [cast.jaw_x, r[1], r[2]], tilt, 0.012, false);
    add(cast.chin.0, cast.chin.1, 0.0, 0.020, false);
    if let Some((c, r)) = cast.angle {
        add(c, r, 0.0, 0.022, true);
    }
    // The neck under the jaw, leaning forward at its top like the neck
    // as drawn, so the jaw's underside slopes down into the throat (v3,
    // the user's decision of 2026-11-28: it ran level back to the neck and
    // the chin read as a box from the side; the helmets' straps follow
    // the new underside).
    add(
        [0.0, -0.115, 0.001],
        [0.042, 0.07, 0.042],
        -0.30,
        0.014,
        false,
    );
    // The brow ridge and the cheekbones.
    let (fwd, high) = cast.brow;
    add(
        [0.029, 0.027, -0.079 - fwd],
        [0.017, high + 0.0025, 0.014],
        0.0,
        0.011,
        true,
    );
    add(
        [0.0, 0.026, -0.086 - fwd * 0.6],
        [0.014, 0.010, 0.010],
        0.0,
        0.008,
        false,
    );
    add(cast.cheek.0, cast.cheek.1, 0.0, cast.cheek.2, true);
    // The nose: the bridge down to the tip – narrow, so its sides turn
    // away from the light seen from the front –, the tip a little
    // forward of it, and the wings, joined to the tip and the cheeks with
    // a small fillet so a crease runs round them (v2: the first nose read
    // flat from the front).
    let (size, bridge, drop) = cast.nose;
    add(
        [0.0, -0.0065 - drop * 0.5, -0.0955],
        [bridge, 0.0215 + drop * 0.5, 0.0098],
        0.46,
        0.004,
        false,
    );
    add(
        [0.0, -0.0255 - drop, -0.1095],
        [0.0086 * size, 0.0084 * size, 0.0096 * size],
        0.0,
        0.004,
        false,
    );
    add(
        [0.0126 * size, -0.0294 - drop, -0.0978],
        [0.0074 * size, 0.0068 * size, 0.0090 * size],
        0.0,
        0.0025,
        true,
    );
    // The mound of the mouth.
    add(
        [0.0, -0.055, -0.083],
        [0.027, 0.017, 0.016],
        0.0,
        0.012,
        false,
    );
    out
}

/// The grid's rows as heights `h` (m from the skull's centre): above
/// [`PIVOT`] a row is the horizontal rays at that height; below, the rays
/// from the axis at [`PIVOT`] tilted down by `(PIVOT − h) / TURN` rad –
/// round the chin and under the jaw to the neck. Denser round the chin's
/// lower edge (v2: the corner from the chin's front to its underside read
/// as a box from the side). The last row points almost straight down
/// and stops near the head's joint, inside the narrowest neck. Without
/// the inset it could stick out when the head turns against the neck.
const ROWS: [f32; 23] = [
    0.052,
    0.035,
    0.029,
    0.023,
    0.017,
    0.011,
    0.005,
    -0.001,
    -0.007,
    -0.014,
    -0.021,
    -0.028,
    at::NOSE_BASE_Y,
    -0.043,
    -0.050,
    -0.056,
    -0.062,
    -0.070,
    -0.079,
    -0.087,
    -0.096,
    -0.106,
    -0.120,
];
/// The grid's columns: the angle round the head's axis (degrees, 0 the
/// middle of the face; mirrored).
/// (v3: two fewer on each side, wider over the smooth cheeks, so the
/// heaviest look stays in the rider's budget with the gloves' cuffs.)
const COLUMNS: [f32; 11] = [0.0, 3.0, 6.0, 9.5, 13.5, 19.0, 26.0, 35.0, 47.0, 62.0, 79.0];
const PIVOT: f32 = -0.070;
const TURN: f32 = 0.05;
/// The axis the rays start from (z from the skull's centre).
const AXIS_Z: f32 = -0.012;
/// The face's skin lies this far over the head's own where both are
/// drawn, and ends this far under it at its rim – a little at the top
/// and the sides (the skull is convex there; a deeper rim would show as
/// a fold in the light), more under the jaw, where the skull meets the
/// neck in a groove.
pub const OVER: f32 = 0.0004;
pub const RIM_UNDER: f32 = 0.0006;
/// Maximum inset on the bottom row. This rim moves with the head,
/// while the neck can be narrower and only partly turned.
pub const RIM_UNDER_JAW: f32 = 0.036;

/// The measures a face shape's parts are placed by (m, from the skull's
/// centre; Classic's are [`at`]'s).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Measures {
    /// The mouth's half width.
    pub mouth_half: f32,
    /// The upper lip's height at the bow's peaks, the lower lip's at the
    /// middle.
    pub lip_up: f32,
    pub lip_down: f32,
    /// How far the lips swell out of the skin (1: Classic's).
    pub swell: f32,
    /// Under the nose (the nose's base) and the size of its tip and
    /// wings (1: Classic's).
    pub nose_base: f32,
    pub nose: f32,
    /// The eyes' lid opening: its width and its height (1: Classic's;
    /// larger at the female end, 4S F3).
    pub eye_wide: f32,
    pub eye_high: f32,
    /// The eyelashes' length (0: lying in the lash line, the male end; 1:
    /// full, the female end).
    pub lash: f32,
    /// The eyebrows' thickness (1: Classic's) and their arch (1:
    /// Classic's; thinner and higher at the female end).
    pub brow_thick: f32,
    pub brow_arch: f32,
}

impl Measures {
    fn of(c: &Cast, female: bool) -> Measures {
        let f = |male: f32, female_end: f32| if female { female_end } else { male };
        Measures {
            mouth_half: c.mouth_half,
            lip_up: at::LIP_UP * 0.93 * c.lips,
            lip_down: at::LIP_DOWN * 0.91 * (1.0 + (c.lips - 1.0) * 0.8),
            swell: 1.0 + (c.lips - 1.0) * 0.7,
            nose_base: at::NOSE_BASE_Y - c.nose.2,
            nose: c.nose.0,
            eye_wide: f(1.0, 1.04),
            eye_high: f(1.0, 1.08),
            lash: f(0.0, 1.0),
            brow_thick: f(1.0, 0.62),
            brow_arch: f(1.0, 1.7),
        }
    }
}

/// The sculpted skin of the face: the grid's rays and how far each
/// reaches.
#[derive(Debug, Clone)]
pub struct Face {
    skull: Vec3,
    /// Column angles (rad, ascending) and row heights (descending).
    a: Vec<f32>,
    h: Vec<f32>,
    /// The reach of each vertex's ray (row-major: `r[j * a.len() + i]`).
    r: Vec<f32>,
    /// The face shape (an index into [`CASTS`]), which end of the
    /// female-to-male slider (4S F3) and its measures.
    shape: usize,
    female: bool,
    m: Measures,
}

/// Where a face shape is the Classic face (0) or its own (1), at column
/// angle `a` (rad) and row height `h`: the Classic face where the hair
/// lies on the head's skin – towards the temples and the sideburns, and
/// at the forehead's top – so every hair piece fitted to it meets every
/// shape's skin as it meets Classic's.
fn keep(a: f32, h: f32) -> f32 {
    let side =
        smooth((a.abs() - 54f32.to_radians()) / 14f32.to_radians()) * smooth((h + 0.05) / 0.02);
    let top = smooth((h - 0.034) / 0.012);
    (1.0 - side) * (1.0 - top)
}

/// How much a face shape must stay inside the Classic face at column
/// angle `a` (rad) and row height `h` (1: never out of it): under the jaw
/// and up its sides to the straps' splitters, where the helmets' straps
/// and buckle are fitted to the Classic face (`crate::helmet`).
fn under_straps(a: f32, h: f32) -> f32 {
    // (Lowest at the chin's front, where only the buckle lies further
    // back under it: a long chin may reach down there.)
    let top = -0.088 + 0.012 * smooth(a.abs() / 50f32.to_radians());
    let jaw = smooth((top - h) / 0.008);
    let side =
        smooth((a.abs() - 58f32.to_radians()) / 10f32.to_radians()) * smooth((-0.048 - h) / 0.012);
    jaw.max(side)
}

/// The centres of the two eyes' surfaces and their sides (−1, 1).
fn eye_centres(s: Vec3) -> [(Vec3, f32); 2] {
    [-1.0f32, 1.0].map(|side| {
        (
            s + Vec3::new(
                side * (at::EYE[0] - at::BALL_IN),
                at::EYE[1],
                at::LID_FRONT + at::BALL + at::LID,
            ),
            side,
        )
    })
}

impl Face {
    fn ray(&self, a: f32, h: f32) -> (Vec3, Vec3) {
        let (y, pitch) = if h >= PIVOT {
            (h, 0.0)
        } else {
            (PIVOT, (h - PIVOT) / TURN)
        };
        (
            self.skull + Vec3::new(0.0, y, AXIS_Z),
            Vec3::new(a.sin() * pitch.cos(), pitch.sin(), -a.cos() * pitch.cos()),
        )
    }

    /// The Classic face (built once per process).
    pub fn get() -> &'static Face {
        Face::of(0)
    }

    /// Face shape `k` (an index into [`CASTS`]; past the list: Classic),
    /// built once per process: its male end, the face as drawn before.
    pub fn of(k: usize) -> &'static Face {
        Face::of_end(k, false)
    }

    /// Face shape `k` at the female (`true`) or the male end of the
    /// slider (4S F3), built once per process.
    pub fn of_end(k: usize, female: bool) -> &'static Face {
        static FACES: [OnceLock<Face>; 2 * SHAPES] = [const { OnceLock::new() }; 2 * SHAPES];
        let k = if k < SHAPES { k } else { 0 };
        FACES[2 * k + usize::from(female)].get_or_init(|| Face::build(k, female))
    }

    /// Which face shape this is (an index into [`CASTS`]).
    pub fn shape(&self) -> usize {
        self.shape
    }

    /// Whether this is the female end of the slider (4S F3).
    pub fn is_female(&self) -> bool {
        self.female
    }

    /// The lid opening's half width (m; Classic's
    /// [`at::EYE_HALF_WIDTH`], wider at the female end).
    pub fn eye_half(&self) -> f32 {
        at::EYE_HALF_WIDTH * self.m.eye_wide
    }

    /// [`lid_edges`] of this face (higher at the female end).
    pub fn lid_edges(&self, t: f32) -> (f32, f32) {
        let (up, down) = lid_edges(t);
        (up * self.m.eye_high, down * self.m.eye_high)
    }

    /// The measures its parts are placed by.
    pub fn measures(&self) -> &Measures {
        &self.m
    }

    fn build(k: usize, female: bool) -> Face {
        let cast = &if female {
            CASTS[k].feminine()
        } else {
            CASTS[k]
        };
        let skull = rider::skull_centre();
        let mut drawn = Shape::default();
        rider::skull_skin(&mut drawn, skull, Detail::High);
        rider::neck_skin(&mut drawn, Detail::High);
        let drawn: Vec<[Vec3; 3]> = drawn.tris().collect();
        let forms = forms(skull, cast);
        let field = |p: Vec3| {
            forms
                .iter()
                .fold(f32::MAX, |d, b| smin(d, b.distance(p), b.k))
        };
        let a: Vec<f32> = COLUMNS[1..]
            .iter()
            .rev()
            .map(|d| -d.to_radians())
            .chain(COLUMNS.iter().map(|d| d.to_radians()))
            .collect();
        let h = ROWS.to_vec();
        let mut face = Face {
            skull,
            a,
            h,
            r: Vec::new(),
            shape: k,
            female,
            m: Measures::of(cast, female),
        };
        // The other shapes – and every female end – keep to the Classic
        // face where the hair and the straps are fitted to it.
        let classic = (k > 0 || female).then(Face::get);
        let (a_max, h_top, h_bot) = (
            face.a[face.a.len() - 1],
            face.h[0],
            face.h[face.h.len() - 1],
        );
        let eyes = eye_centres(skull);
        let mut r = Vec::with_capacity(face.a.len() * face.h.len());
        for (j, &h) in face.h.iter().enumerate() {
            for (i, &a) in face.a.iter().enumerate() {
                let (o, d) = face.ray(a, h);
                let skin = ray_last_hit(o, d, &drawn).unwrap_or(0.0);
                let rim = i == 0 || j == 0 || i + 1 == face.a.len() || j + 1 == face.h.len();
                if rim {
                    // The sides of the last rows used to follow the
                    // *outside* of the unscaled neck. They stuck out in
                    // little points on narrow necks and on a head turn.
                    // Leave the strap anchors above the last row alone.
                    let under = if j + 1 == face.h.len() {
                        RIM_UNDER_JAW
                    } else {
                        RIM_UNDER
                    };
                    // Preserve a small arc around the axis, so all of
                    // the grid triangles have positive area.
                    r.push((skin - under).max(0.021));
                    continue;
                }
                // Where the ray leaves the forms: from outside inwards.
                let mut t = 0.2;
                while t > 0.0 && field(o + d * t) > 0.0 {
                    t -= 0.002;
                }
                let (mut lo, mut hi) = (t.max(0.0), t + 0.002);
                for _ in 0..16 {
                    let m = (lo + hi) / 2.0;
                    if field(o + d * m) > 0.0 {
                        hi = m
                    } else {
                        lo = m
                    }
                }
                let mut form = (lo + hi) / 2.0;
                // The eye sockets: the skin stays behind the lids.
                for (c, _) in eyes {
                    let p = o + d * form;
                    let q = p - c;
                    // (Only in and just round the lid opening: the lids
                    // run out onto the skin above and below it.)
                    let off = Vec3::new(
                        (q.x - side_of(c, skull) * at::BALL_IN) / (0.0165 * face.m.eye_wide),
                        q.y / (0.0075 * face.m.eye_high),
                        0.0,
                    )
                    .length();
                    let w = 1.0 - smooth((off - 0.85) / 0.5);
                    if w > 0.0 {
                        // Where the ray leaves the lids' sphere.
                        // (2 mm behind the eye's white.)
                        let rr = at::BALL - 0.002;
                        let b = d.dot(o - c);
                        let disc = b * b - ((o - c).length_squared() - rr * rr);
                        if disc > 0.0 {
                            let out = -b + disc.sqrt();
                            form += (out.min(form) - form) * w;
                        }
                    }
                }
                let over = skin + OVER;
                // As the chin runs back into the throat, lift the sides
                // towards the ears. A level underside here made a second
                // straight edge appear under the chin in the mirror.
                let under = smooth((-h - 0.087) / 0.019);
                form -= 0.016 * under * a.sin().powi(2);
                // Towards the temples the face ends earlier: the hair
                // lies on the head's own skin there.
                let side = a_max - 34f32.to_radians() * smooth(h / h_top);
                let edge = ((side - a.abs()) / 20f32.to_radians())
                    .min((h_top - h) / 0.02)
                    .min((h - h_bot) / 0.02);
                let mut reach = over + (form.max(over) - over) * smooth(edge);
                if let Some(c) = classic {
                    let base = c.r[j * face.a.len() + i];
                    reach = base + (reach - base) * keep(a, h);
                    reach -= (reach - base).max(0.0) * under_straps(a, h);
                }
                r.push(reach);
            }
        }
        // The small fillet between bridge, tip and upper lip spans
        // less than a grid cell. Filter just the middle of the nose
        // along its profile, so an entire step does not fall on one
        // row at a particular size of the nose.
        let stride = face.a.len();
        for (i, &a) in face.a.iter().enumerate() {
            let width = 1.0 - smooth((a.abs().to_degrees() - 3.0) / 6.0);
            if width <= 0.0 {
                continue;
            }
            let mut last = r[i];
            for (j, &h) in face.h.iter().enumerate().take(face.h.len() - 1).skip(1) {
                let k = j * stride + i;
                let here = r[k];
                let strength = width * (1.0 - smooth(((h + 0.025).abs() - 0.012) / 0.007));
                r[k] += strength * 0.16 * (last + r[k + stride] - 2.0 * here);
                last = here;
            }
        }
        face.r = r;
        face
    }

    /// The point of the face's surface at column angle `a` (rad) and row
    /// height `h` – on the grid as drawn (bilinear between its vertices) –
    /// and the direction out of the head there (its ray).
    pub fn surface(&self, a: f32, h: f32) -> (Vec3, Vec3) {
        let cell = |v: &[f32], x: f32, up: bool| {
            let n = v.len();
            let i = (0..n - 1)
                .find(|&i| if up { x <= v[i + 1] } else { x >= v[i + 1] })
                .unwrap_or(n - 2);
            (i, ((x - v[i]) / (v[i + 1] - v[i])).clamp(0.0, 1.0))
        };
        let (i, u) = cell(&self.a, a, true);
        let (j, v) = cell(&self.h, h, false);
        let n = self.a.len();
        let r = |i: usize, j: usize| self.r[j * n + i];
        let top = r(i, j) + (r(i + 1, j) - r(i, j)) * u;
        let bottom = r(i, j + 1) + (r(i + 1, j + 1) - r(i, j + 1)) * u;
        let (o, d) = self.ray(a, h);
        (o + d * (top + (bottom - top) * v), d)
    }

    /// The point of the face's surface `x` to the side at height `y` (m
    /// from the skull's centre; above the chin, [`PIVOT`]) and the
    /// direction out of the head there.
    pub fn on(&self, x: f32, y: f32) -> (Vec3, Vec3) {
        self.surface(self.angle(x, y), y.max(PIVOT))
    }

    /// The column angle (rad) at which the surface is `x` to the side at
    /// height `y` (at least [`PIVOT`]).
    pub fn angle(&self, x: f32, y: f32) -> f32 {
        let y = y.max(PIVOT);
        let (mut lo, mut hi) = (self.a[0], self.a[self.a.len() - 1]);
        for _ in 0..28 {
            let m = (lo + hi) / 2.0;
            if self.surface(m, y).0.x - self.skull.x < x {
                lo = m
            } else {
                hi = m
            }
        }
        (lo + hi) / 2.0
    }

    /// The grid's vertex `(i, j)`: its point and its ray's direction.
    fn vertex(&self, i: usize, j: usize) -> (Vec3, Vec3) {
        let (o, d) = self.ray(self.a[i], self.h[j]);
        (o + d * self.r[j * self.a.len() + i], d)
    }

    fn size(&self) -> (usize, usize) {
        (self.a.len(), self.h.len())
    }

    /// The skull's centre (rest-pose model coordinates).
    pub fn skull(&self) -> Vec3 {
        self.skull
    }

    /// How far `p` lies out of the face's surface, along the grid's ray
    /// through it (m; negative: under the skin).
    pub fn over(&self, p: Vec3) -> f32 {
        let (a, h, reach) = self.param(p);
        let on = self.surface(a, h).0;
        reach - (on - self.ray(a, h).0).length()
    }

    /// The grid's column angle `a`, row height `h` of the ray through `p`
    /// and how far along it `p` is.
    pub fn param(&self, p: Vec3) -> (f32, f32, f32) {
        let q = p - self.skull - Vec3::new(0.0, 0.0, AXIS_Z);
        let flat = (q.x * q.x + q.z * q.z).sqrt();
        let below = q.y - PIVOT;
        let (h, reach) = if below >= 0.0 {
            (q.y, flat)
        } else {
            (
                PIVOT + below.atan2_st(flat) * TURN,
                (flat * flat + below * below).sqrt(),
            )
        };
        (q.x.atan2_st(-q.z), h, reach)
    }
}

/// Which side of the head an eye's centre `c` is on (−1, 1).
fn side_of(c: Vec3, skull: Vec3) -> f32 {
    (c.x - skull.x).signum()
}

/// 0 below 0, 1 above 1, smooth between.
fn smooth(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

fn grey(v: f32) -> [f32; 4] {
    [v, v, v, 1.0]
}

/// A grid of `nx × ny` vertices as triangles facing `out(i, j)`; `keep`
/// says which cells are drawn. Vertices no cell uses are left out.
fn grid(
    s: &mut Shape,
    (nx, ny): (usize, usize),
    at: impl Fn(usize, usize) -> (Vec3, [f32; 4]),
    out: impl Fn(usize, usize) -> Vec3,
    keep: impl Fn(usize, usize) -> bool,
) {
    let mut index = vec![u32::MAX; nx * ny];
    let (mut verts, mut colours, mut tris) = (Vec::new(), Vec::new(), Vec::new());
    let mut facing = 0.0;
    for j in 0..ny - 1 {
        for i in 0..nx - 1 {
            if !keep(i, j) {
                continue;
            }
            let mut v = [0u32; 4];
            for (k, (di, dj)) in [(0, 0), (1, 0), (0, 1), (1, 1)].into_iter().enumerate() {
                let n = (j + dj) * nx + i + di;
                if index[n] == u32::MAX {
                    index[n] = verts.len() as u32;
                    let (p, c) = at(i + di, j + dj);
                    verts.push(p);
                    colours.push(c);
                }
                v[k] = index[n];
            }
            let p = |k: usize| verts[v[k] as usize];
            facing += (p(1) - p(0)).cross(p(2) - p(0)).dot(out(i, j));
            // The cells' diagonals mirrored at the grid's middle, so a
            // mirrored part is mirrored triangle for triangle (v2: with one
            // diagonal everywhere a beard's edge ran smooth on one cheek
            // and in steps on the other).
            let cells = if 2 * i > nx - 2 {
                [[v[0], v[1], v[3]], [v[0], v[3], v[2]]]
            } else {
                [[v[0], v[1], v[2]], [v[1], v[3], v[2]]]
            };
            for t in cells {
                // Cells folded to nothing (a tapered end) are left out.
                let [a, b, c] = t.map(|k| verts[k as usize]);
                if (b - a).cross(c - a).length() < 1e-10 {
                    continue;
                }
                tris.push(t);
            }
        }
    }
    // One winding for the whole grid (a part that turns back on itself,
    // as the long beard's underside, keeps facing out of itself):
    // counter-clockwise seen from outside.
    if facing < 0.0 {
        for t in &mut tris {
            t.swap(1, 2);
        }
    }
    let from = s.positions.len();
    let mut part = Shape::default();
    part.add_smooth(&verts, &tris);
    part.smooth_by_angle();
    let base = from as u32;
    s.positions.extend(part.positions);
    s.normals.extend(part.normals);
    s.indices.extend(part.indices.into_iter().map(|i| base + i));
    s.colour_from(from, |k| colours[k]);
}

// The two pieces meet around each eyelid. Give the socket and the
// outer lid the same gently convex plane there, retaining the crease
// on the inside and the sharper turn at the bridge of the nose.
fn orbital_normal(q: Vec3, n: Vec3, amount: f32) -> Vec3 {
    let a = (q.x.abs() - at::EYE[0]) / 0.020;
    let b = (q.y - at::EYE[1]) / 0.015;
    let plane = Vec3::new(q.x * (3.4 + a * 4.0), b * 0.12, -1.0).normalize();
    let socket = (1.0 - smooth((a * a + b * b - 0.65) / 1.12)) * smooth((-q.z - 0.046) / 0.019);
    n.lerp(plane, amount * socket).normalize_or(n)
}

/// The face's skin (paint slot `skin`): the whole grid, shaded a little
/// in the eye sockets, under the nose and under the lower lip.
fn skin(f: &Face, s: &mut Shape) {
    let first = s.positions.len();
    let size = f.size();
    grid(
        s,
        size,
        |i, j| {
            let p = f.vertex(i, j).0;
            (p, skin_colour(f, p))
        },
        |i, j| f.vertex(i, j).1,
        |_, _| true,
    );
    for (&p, n) in s.positions[first..].iter().zip(&mut s.normals[first..]) {
        let q = p - f.skull;
        *n = skin_normal(q, *n);
    }
}

// Use the same lighting at the bare edge of a beard and on the cheek.
fn skin_normal(q: Vec3, n: Vec3) -> Vec3 {
    let forehead = smooth((q.y - 0.021) / 0.025);
    let temple = smooth((q.x.abs() - 0.048) / 0.017) * smooth((q.y + 0.075) / 0.036);
    // Down the sides, the last two columns approach the skull as
    // the jaw narrows. Position alone would lose the blend there.
    let side = smooth((q.x.abs() / (AXIS_Z - q.z).max(0.001) - 0.84) / 1.33);
    let weight = forehead.max(temple).max(side);
    let n0 = n.lerp(rider::skull_normal(q), weight).normalize_or(n);
    orbital_normal(q, n0, 0.86)
}

/// Broad planes instead of a uniform tint. The colour multiplies the
/// rider's chosen skin tone. Taper before the hair and skull seam. The
/// soft shadows follow the socket and the underside of the lower lip.
fn skin_colour(f: &Face, p: Vec3) -> [f32; 4] {
    let q = p - f.skull;
    let soft = |x: f32, y: f32, rx: f32, ry: f32| {
        let d = ((q.x.abs() - x) / rx).powi(2) + ((q.y - y) / ry).powi(2);
        (1.0 - d).max(0.0).powi(2)
    };
    let front = smooth((-q.z - 0.033) / 0.04) * (1.0 - smooth((q.x.abs() - 0.054) / 0.016));
    let orbit = soft(at::EYE[0], at::EYE[1] + 0.004, 0.032, 0.023);
    let cheek = soft(0.040, -0.024, 0.037, 0.035);
    let lip = soft(0.0, at::MOUTH_Y - 0.010, 0.025, 0.010);
    let side = soft(0.058, -0.053, 0.033, 0.040);
    let corner = soft(f.m.mouth_half, at::MOUTH_Y, 0.008, 0.010);
    let philtrum = soft(0.0, f.m.nose_base - 0.006, 0.0045, 0.010);
    let cheekbone = soft(0.045, -0.013, 0.021, 0.013);
    let hollow = soft(0.051, -0.041, 0.018, 0.023);
    let shadow =
        0.24 * orbit + 0.21 * lip + 0.12 * side + 0.23 * corner + 0.16 * philtrum + 0.12 * hollow
            - 0.055 * cheekbone;
    let shade = skin_shade(f, p) * (1.0 - front * shadow).min(1.0);
    let warm =
        front * (0.20 * cheek + 0.082 * orbit + 0.084 * soft(0.0, f.m.nose_base, 0.019, 0.017));
    [
        shade,
        shade * (1.0 - warm),
        shade * (1.0 - 0.87 * warm),
        1.0,
    ]
}

/// The shade of the face's skin at `p` (1: none): the nose's underside
/// and the creases round its wings (see [`skin`]).
fn skin_shade(f: &Face, p: Vec3) -> f32 {
    let q = p - f.skull;
    let blob = |x: f32, y: f32, rx: f32, ry: f32| {
        let d = Vec3::new((q.x - x) / rx, (q.y - y) / ry, 0.0).length();
        1.0 - smooth(d)
    };
    let (base, size) = (f.m.nose_base, f.m.nose);
    let under = blob(0.0, base + 0.003, 0.013 * size, 0.006);
    let creases = blob(-0.018 * size, base + 0.005, 0.006, 0.010)
        + blob(0.018 * size, base + 0.005, 0.006, 0.010);
    1.0 - 0.16 * under - 0.18 * creases.min(1.0)
}

/// The vertex colour of facial hair: its density and the shade of the
/// skin under it.
fn hair_rgba(f: &Face, p: Vec3, dense: f32) -> [f32; 4] {
    // Match the cheek where the hair thins. The skin stores
    // (shade, shade - blush, shade - 0.87 * blush). Use the spare
    // range above the density in blue. The old format (blue equal
    // to red) still gives an untinted shade in gear.wesl.
    let [shade, green, _, _] = skin_colour(f, p);
    let blush = shade - green;
    [dense, shade, dense + (1.0 - dense) * blush, 1.0]
}

/// A point of an eye's surface: `px` towards the temple and `py` up from
/// the pupil (m), on the sphere of radius `r` round the eye's centre `c`.
fn ball(c: Vec3, side: f32, px: f32, py: f32, r: f32) -> Vec3 {
    let (mut dx, mut dy) = (px + at::BALL_IN, py);
    // Never past the sphere's side: its rim stays 16° short of it.
    let off = (dx * dx + dy * dy).sqrt();
    if off > 0.96 * r {
        (dx, dy) = (dx * 0.96 * r / off, dy * 0.96 * r / off);
    }
    let depth = (r * r - dx * dx - dy * dy).sqrt();
    Vec3::new(c.x + side * dx, c.y + dy, c.z - depth)
}

/// The lid edges at `t` (−1 the inner corner … 1 the outer): up and down
/// from the pupil's height.
fn lid_edges(t: f32) -> (f32, f32) {
    let open = (1.0 - t * t).max(0.0);
    // The outer corner is a little higher. Bring the lower lid up
    // over the iris and keep its arc flatter than the upper lid.
    let lift = 0.00055 * t;
    (
        lift + at::LID_UP * open.powf(0.64) * (1.0 - 0.22 * t),
        lift - at::LID_DOWN * 0.84 * open.powf(0.78) * (1.0 + 0.15 * t),
    )
}

/// The eyes (near model): the white (paint slot `eye_white`, shaded under
/// the upper lid and into the corners), the iris with its pupil (`iris`:
/// the rider's eye colour; the vertex colours make the pupil black, the
/// rim dark), a glint (`eye_glint`), the lids (`skin`, from their edges out
/// into the face's skin) and the lash line on the upper lid (`eye`).
fn eyes(f: &Face, p: &mut Parts) {
    const N: usize = 6;
    let t_of = |m: usize| -1.0 + 2.0 * m as f32 / N as f32;
    for (c, side) in eye_centres(f.skull) {
        let out = |_: usize, _: usize| Vec3::NEG_Z;
        let (rb, rl) = (at::BALL, at::BALL + at::LID);
        // The white: the lid opening and a little under the lids.
        grid(
            p.slot("eye_white"),
            (N + 1, 4),
            |m, k| {
                let t = t_of(m);
                // The two lids meet at the corners. Taper the white
                // with them so it cannot make a separate light triangle.
                let (up, down) = f.lid_edges(t * 0.995);
                let v = k as f32 / 3.0;
                let tuck = 0.0006 * (1.0 - t.powi(4));
                let y = up + tuck + (down - up - 2.0 * tuck) * v;
                let corner = 1.0 - 0.3 * t.abs().powi(3);
                let lid = [0.49, 0.78, 0.93, 0.74][k];
                (ball(c, side, t * f.eye_half(), y, rb), grey(lid * corner))
            },
            out,
            |_, _| true,
        );
        // The iris and the pupil: rings round the pupil's axis (radius,
        // shade): the pupil black, the iris lighter towards its middle,
        // its rim dark; the top lies in the lid's shadow.
        const RINGS: [(f32, f32); 4] = [
            (at::PUPIL, 0.02),
            (at::PUPIL + 0.0005, 0.85),
            (0.0042, 1.0),
            (at::IRIS, 0.42),
        ];
        const AROUND: usize = 10;
        let mut verts = vec![ball(c, side, 0.0, 0.0, rb + 0.0003)];
        let mut shades = vec![grey(0.02)];
        for (r, v) in RINGS {
            for m in 0..AROUND {
                let phi = m as f32 / AROUND as f32 * 2.0 * PI;
                verts.push(ball(c, side, r * phi.cos(), r * phi.sin(), rb + 0.0003));
                shades.push(grey(v * (1.0 - 0.35 * smooth(phi.sin() * r / at::IRIS))));
            }
        }
        // Counter-clockwise seen from the front (−z) on either side.
        let face = |t: [usize; 3]| {
            let t = t.map(|k| k as u32);
            if side > 0.0 { [t[0], t[2], t[1]] } else { t }
        };
        let mut tris = Vec::new();
        for m in 0..AROUND {
            let n = (m + 1) % AROUND;
            tris.push(face([0, 1 + m, 1 + n]));
            for k in 0..RINGS.len() - 1 {
                let (i, o) = (1 + k * AROUND, 1 + (k + 1) * AROUND);
                tris.push(face([i + m, o + m, o + n]));
                tris.push(face([i + m, o + n, i + n]));
            }
        }
        let iris = p.slot("iris");
        let from = iris.positions.len();
        iris.add_smooth(&verts, &tris);
        iris.colour_from(from, |k| shades[k]);
        // The glint: up and to the rider's right in both eyes.
        let (gx, gy) = (-side * 0.0021, 0.0019);
        let mut fan = vec![ball(c, side, gx, gy, rb + 0.0006)];
        fan.extend((0..6).map(|k| {
            let phi = k as f32 / 6.0 * 2.0 * PI;
            ball(
                c,
                side,
                gx + 0.0009 * phi.cos(),
                gy + 0.0009 * phi.sin(),
                rb + 0.0006,
            )
        }));
        let tris: Vec<[u32; 3]> = (0..6u32)
            .map(|k| {
                let (a, b) = (1 + k, 1 + (k + 1) % 6);
                // Counter-clockwise seen from the front (−z) on either side.
                if side > 0.0 { [0, b, a] } else { [0, a, b] }
            })
            .collect();
        let glint = p.slot("eye_glint");
        let from = glint.positions.len();
        glint.add_smooth(&fan, &tris);
        // White vertex colours (no change): Blender gives every primitive
        // of a mesh with a colour attribute one, so a node is coloured in
        // all its parts or in none (the round trip, 15F).
        glint.colour_from(from, |_| [1.0; 4]);
        // The lids: from the edge out into the face's skin.
        for upper in [true, false] {
            let skin = p.slot("skin");
            let first = skin.positions.len();
            grid(
                skin,
                (N + 1, 3),
                |m, row| {
                    // Reverse the upper rows so each quad uses the short
                    // diagonal over the convex outer corner of the eye.
                    let k = if upper { 2 - row } else { row };
                    let t = t_of(m);
                    let (up, down) = f.lid_edges(t);
                    let edge = if upper { up } else { down };
                    let reach = if upper { 0.014 } else { -0.0115 };
                    let far = reach * (1.0 - (0.72 * t).powi(2)).sqrt();
                    let v = if upper {
                        k as f32 * 0.5
                    } else {
                        [0.0, 0.45, 1.0][k]
                    };
                    // The flat triangles between samples cut into a sphere.
                    // Lift the fold so the moving lid can pass beneath it.
                    let ridge = upper && k == 1;
                    let clearance = if ridge { 0.0008 } else { 0.0 };
                    let width = if ridge { 0.0008 } else { 0.004 * v };
                    let px = t * (f.eye_half() + width);
                    let py = edge + (far - edge) * v;
                    let x = c.x + side * (px + at::BALL_IN) - f.skull.x;
                    let (skin, d) = f.on(x, c.y + py - f.skull.y);
                    let p = if k < 2 {
                        ball(c, side, px, py, rl + clearance)
                    } else {
                        skin - d * 0.0006
                    };
                    // The upper lid's fold, a little darker.
                    let colour = skin_colour(f, p);
                    let fold = if upper {
                        [0.91, 0.80, 1.0]
                    } else {
                        [0.945, 0.99, 1.0]
                    };
                    (
                        p,
                        [
                            colour[0] * fold[k],
                            colour[1] * fold[k],
                            colour[2] * fold[k],
                            1.0,
                        ],
                    )
                },
                out,
                |_, _| true,
            );
            // The lid and the socket are separate meshes. Ease the
            // lid's normals towards the cheek and brow at the outer edge
            // so that it does not catch light like a strip of plastic.
            for i in first..skin.positions.len() {
                let v = skin.positions[i] - f.skull;
                let x = (v.x - c.x + f.skull.x).abs() / f.eye_half();
                let y = (v.y - at::EYE[1]).abs() / 0.011;
                let outer = smooth((x.max(y) - 0.35) / 0.57);
                let n = skin.normals[i];
                skin.normals[i] = orbital_normal(v, n, 0.58 + 0.38 * outer);
            }
        }
        // The lash line along the upper lid's edge, thinning inwards; at
        // the female end (4S F3) its upper edge stands out as the
        // eyelashes – up and forward, longest towards the outer corner (no
        // triangles of their own: the riders' budget).
        grid(
            p.slot("eye"),
            (N + 1, 2),
            |m, k| {
                let t = t_of(m);
                let up = f.lid_edges(t).0;
                let thick = 0.0003 + 0.0011 * smooth((t + 1.0) / 0.9) * smooth((1.02 - t) / 0.25);
                let p = if k == 0 {
                    let long = smooth((t + 1.0) / 0.7)
                        * (0.55 + 0.45 * smooth((t + 0.2) / 0.9))
                        * smooth((1.06 - t) / 0.22);
                    let len = f.m.lash * 0.0026 * long;
                    ball(c, side, t * f.eye_half(), up + thick, rl + 0.0003)
                        + Vec3::new(side * 0.18 * t * len, 0.62 * len, -0.78 * len)
                } else {
                    ball(c, side, t * f.eye_half(), up - 0.0004, rl + 0.0009)
                };
                (p, grey(1.0))
            },
            out,
            |_, _| true,
        );
    }
}

/// The eyeliner (4S F3; paint slot `liner`, the make-up's colour): a band
/// along each upper lid's edge, just over the lash line, thin at the inner
/// corner and wider towards the outer one, where a short wing runs out
/// and up onto the skin. Its own node ([`rider::FaceNodes::liner`]), shown
/// when the rider wears eyeliner; it follows the slider like the eyes.
fn liner(f: &Face) -> Parts {
    const N: usize = 3;
    const WING: usize = 1;
    let mut p = Parts::new();
    for (c, side) in eye_centres(f.skull) {
        let rl = at::BALL + at::LID;
        grid(
            p.slot("liner"),
            (N + 1 + WING, 2),
            |m, k| {
                if m <= N {
                    let t = -1.0 + 2.0 * m as f32 / N as f32;
                    let up = f.lid_edges(t).0;
                    let wide = 0.0003 + 0.0011 * smooth((t + 0.4) / 1.4);
                    let y = if k == 0 {
                        up - 0.0001
                    } else {
                        up + 0.0005 + wide
                    };
                    let lid = ball(c, side, t * f.eye_half(), y, rl + 0.0011);
                    // (Over the skin where the corners run into it.)
                    let (skin, d) = f.on(lid.x - f.skull.x, lid.y - f.skull.y);
                    let onto = skin + d * 0.0004;
                    let at = if onto.z < lid.z { onto } else { lid };
                    (at, grey(1.0))
                } else {
                    // The wing: out and up from the outer corner, to a point.
                    let w = (m - N) as f32 / WING as f32;
                    let px = f.eye_half() + 0.0042 * w;
                    let low = 0.0002 + 0.0024 * w;
                    let y = if k == 0 {
                        low
                    } else {
                        low + (0.0016 + 0.0004) * (1.0 - w) + 0.00015
                    };
                    let x = c.x + side * (px + at::BALL_IN) - f.skull.x;
                    let (skin, d) = f.on(x, c.y + y - f.skull.y);
                    // On the skin beyond the corner (one surface: no fold
                    // where the lid's sphere and the skin meet).
                    (skin + d * 0.0006, grey(1.0))
                }
            },
            // (Out of the face; the wing turns towards the temple.)
            |m, _| {
                if m <= N {
                    Vec3::NEG_Z
                } else {
                    Vec3::new(side * 0.5, 0.0, -0.85).normalize()
                }
            },
            |_, _| true,
        );
    }
    p
}

/// The Classic face's lip lines ([`Face::lip_lines`]).
pub fn lip_lines(t: f32) -> (f32, f32, f32) {
    Face::get().lip_lines(t)
}

impl Face {
    /// The upper lip's top edge, the line between the lips and the lower
    /// lip's lower edge at `t` (−1 … 1 across the mouth), as heights (m
    /// from the skull's centre): a cupid's bow, the line dipping at the
    /// middle and lifting a little at the corners.
    pub fn lip_lines(&self, t: f32) -> (f32, f32, f32) {
        let taper = (1.0 - t.abs().powf(2.2)).max(0.0).powf(0.8).max(0.06);
        let bow = 1.0 - 0.24 * (-(t / 0.11).powi(2)).exp();
        let line = at::MOUTH_Y - 0.00052 * (-(t / 0.25).powi(2)).exp() + 0.00155 * t * t
            - 0.00035 * t.powi(4);
        let top = line + self.m.lip_up * bow * taper;
        let fall = (1.0 - t * t).max(0.0).powf(0.85).max(0.05);
        (top, line, line - self.m.lip_down * fall)
    }

    /// How far `q` (from the skull's centre) is from the lips' red (m; 0
    /// on it), the lower lip dropped by `drop`.
    pub fn from_lips(&self, q: Vec3, drop: f32) -> f32 {
        let half = self.m.mouth_half;
        let t = (q.x / half).clamp(-1.0, 1.0);
        let (top, _, bottom) = self.lip_lines(t);
        let dx = (q.x.abs() - half).max(0.0);
        let dy = (q.y - top).max(bottom - drop - q.y).max(0.0);
        (dx * dx + dy * dy).sqrt()
    }
}

/// The lips (paint slot `lips`; near model): the upper lip and the dark
/// inside of the mouth (`eye`) for the [`rider::LIPS`] node, the lower lip
/// for [`rider::LIP_LOWER`]. Both lie in the face's skin at their edges
/// and swell out of it; the vertex colours darken the upper lip (it faces
/// down) and the line where the lips meet.
fn lips(f: &Face) -> (Parts, Parts) {
    const T: [f32; 13] = [
        -1.0, -0.82, -0.6, -0.38, -0.2, -0.09, 0.0, 0.09, 0.2, 0.38, 0.6, 0.82, 1.0,
    ];
    let out = |_: usize, _: usize| Vec3::NEG_Z;
    let on = |t: f32, y: f32, swell: f32| {
        let (p, d) = f.on(t * f.m.mouth_half, y);
        p + d * swell
    };
    let k = f.m.swell;
    let full = |t: f32| k * (1.0 - t.abs().powf(2.5)).max(0.0).powf(0.7);
    let (mut upper, mut lower) = (Parts::new(), Parts::new());
    grid(
        upper.slot("lips"),
        (T.len(), 4),
        |m, k| {
            let t = T[m];
            let (top, line, _) = f.lip_lines(t);
            let v = k as f32 / 3.0;
            // (At the corners the lip lies flat in the skin.)
            let swell = -0.0005 + [0.0, 0.0018, 0.0023, 0.0010][k] * full(t);
            let shade = [0.94, 0.89, 0.76, 0.41][k];
            (on(t, top + (line - top) * v, swell), grey(shade))
        },
        out,
        |_, _| true,
    );
    // The dark inside: on the skin behind the closed lower lip, shown
    // where it drops.
    grid(
        upper.slot("eye"),
        (7, 3),
        |m, k| {
            let t = (m as f32 / 3.0 - 1.0) * 0.62;
            let (_, line, _) = f.lip_lines(t);
            let deep = rider::face::LIP_DROP_M + 0.0008;
            let round = (1.0 - t * t / 0.62f32.powi(2)).max(0.04).sqrt();
            let y = line + 0.0002 - deep * (k as f32 / 2.0) * round;
            (on(t, y, 0.0001), grey(1.0))
        },
        out,
        |_, _| true,
    );
    grid(
        lower.slot("lips"),
        (T.len(), 5),
        |m, k| {
            let t = T[m];
            let (_, line, bottom) = f.lip_lines(t);
            let v = [0.0, 0.3, 0.68, 1.0, 1.0][k];
            // The last row turns back into the head: the lip keeps its
            // lower edge when it drops over the chin.
            let swell = -0.0005 + [0.0010, 0.0029, 0.0025, 0.0, -0.003][k] * full(t);
            let shade = [0.51, 0.94, 1.0, 0.95, 0.93][k];
            let y = line + (bottom - line) * v - if k == 4 { 0.0006 } else { 0.0 };
            (on(t, y, swell), grey(shade))
        },
        out,
        |_, _| true,
    );
    (upper, lower)
}

/// The eyebrows (paint slot `hair`, density in the vertex colours): an
/// arch on the brow ridge, thick at the inner end, thin at the tail.
fn brows(f: &Face, s: &mut Shape) {
    for side in [-1.0f32, 1.0] {
        grid(
            s,
            (6, 3),
            |m, k| {
                // Turn with the temple at the columns of the actual
                // face mesh, even between the two ends of the slider.
                let a = COLUMNS[2 + m];
                let t = (a - COLUMNS[2]) / (COLUMNS[7] - COLUMNS[2]);
                let arch =
                    at::BROW_Y + 0.0045 * f.m.brow_arch * (PI * t.powf(0.8)).sin() - 0.0035 * t;
                let half = (0.0038 - 0.0025 * t) * f.m.brow_thick;
                let (y, lift, dense) = match k {
                    0 => (arch + half, 0.0002, 0.12),
                    1 => (arch, 0.0011 * f.m.brow_thick, 1.0),
                    _ => (arch - half, 0.0002, 0.22),
                };
                let (p, d) = f.surface(side * a.to_radians(), y);
                let ends = smooth(t / 0.12) * smooth((1.0 - t) / 0.2);
                (p + d * lift, hair_rgba(f, p, dense * (0.35 + 0.65 * ends)))
            },
            |_, _| Vec3::NEG_Z,
            |_, _| true,
        );
    }
}

/// The two dark openings follow the underside of the nose. A disc in
/// front of this steep slope can cut several millimetres into the tip.
/// Keep each side of the opening on one of the cell's two triangles,
/// with the same barycentric weights on both ends of a face morph.
fn nostrils(f: &Face, s: &mut Shape) {
    // The cell between 3 and 6 degrees, from the tip to the base.
    let j = ROWS
        .iter()
        .position(|&y| y == at::NOSE_BASE_Y)
        .expect("row at the base of the nose");
    let mid = f.a.len() / 2;
    for (inner, outer) in [(mid - 1, mid - 2), (mid + 1, mid + 2)] {
        let a = f.vertex(inner, j - 1).0;
        let b = f.vertex(outer, j - 1).0;
        let c = f.vertex(inner, j).0;
        let d = f.vertex(outer, j).0;
        // The diagonal of the mirrored grid runs from a to d.
        // Centre and both ends of the cut lie on it.
        let fan = [
            (0.62, 0.62),
            (0.50, 0.50),
            (0.74, 0.45),
            (0.94, 0.51),
            (0.89, 0.63),
            (0.72, 0.72),
            (0.37, 0.855),
            (0.05, 0.805),
            (0.12, 0.65),
        ]
        .map(|(u, v): (f32, f32)| {
            let p = if u > v {
                a * (1.0 - u) + b * (u - v) + d * v
            } else {
                a * (1.0 - v) + c * (v - u) + d * u
            };
            p - Vec3::Z * 0.00025
        });
        let tris = std::array::from_fn::<_, 8, _>(|k| {
            let (i, j) = (k as u32 + 1, (k as u32 + 1) % 8 + 1);
            if inner < outer { [0, i, j] } else { [0, j, i] }
        });
        s.add_smooth(&fan, &tris);
    }
}

/// A thin band on the skin along `path` (points as `(x, y)` from the
/// skull's centre), `half` wide at its middle, pointed at its ends.
fn crease(f: &Face, s: &mut Shape, path: &[[f32; 2]], half: f32) {
    // Every stretch in two, so the band follows the skin between the
    // path's points.
    let mut fine = Vec::new();
    for w in path.windows(2) {
        fine.push(w[0]);
        fine.push([(w[0][0] + w[1][0]) / 2.0, (w[0][1] + w[1][1]) / 2.0]);
    }
    fine.push(path[path.len() - 1]);
    let path = if path.len() == 4 { &fine[..] } else { path };
    let pts: Vec<(Vec3, Vec3)> = path.iter().map(|q| f.on(q[0], q[1])).collect();
    let n = pts.len();
    grid(
        s,
        (n, 2),
        |m, k| {
            let (p, d) = pts[m];
            let along = pts[(m + 1).min(n - 1)].0 - pts[m.saturating_sub(1)].0;
            let across = d.cross(along).normalize_or(Vec3::X);
            let t = m as f32 / (n - 1) as f32;
            let w = half * (0.15 + 0.85 * (PI * t).sin());
            (
                p + d * 0.0003 + across * if k == 0 { w } else { -w },
                grey(1.0),
            )
        },
        |m, _| pts[m].1,
        |_, _| true,
    );
}

/// The face's lines with the age (paint slot `skin_line`): `deep` false
/// from the 40s (crow's feet, the folds from the nose to the mouth's
/// corners), true from the 60s (longer and wider, lines under the eyes
/// and on the forehead).
fn lines(f: &Face, deep: bool) -> Parts {
    let mut p = Parts::new();
    let s = p.slot("skin_line");
    let k = if deep { 1.0 } else { 0.0 };
    for side in [-1.0f32, 1.0] {
        let x = |v: f32| side * v;
        // From the nose's wing round the mouth's corner.
        crease(
            f,
            s,
            &[
                [x(0.0165), -0.028],
                [x(0.0215), -0.037],
                [x(0.0265), -0.047],
                [x(0.0295), -0.056 - 0.006 * k],
            ],
            0.0005 + 0.0003 * k,
        );
        // Crow's feet at the outer corners.
        let fan: &[f32] = if deep {
            &[0.35, 0.0, -0.35]
        } else {
            &[0.22, -0.22]
        };
        for slope in fan {
            let x0 = at::EYE[0] + f.eye_half() + 0.003;
            let len = 0.0065 + 0.002 * k;
            crease(
                f,
                s,
                &[
                    [x(x0), at::EYE[1] + 0.0015 * slope.signum()],
                    [x(x0 + len / 2.0), at::EYE[1] + slope * len / 2.0],
                    [x(x0 + len), at::EYE[1] + slope * len],
                ],
                0.00035 + 0.00015 * k,
            );
        }
        if deep {
            // Under the eye.
            crease(
                f,
                s,
                &[
                    [x(0.020), -0.0075],
                    [x(0.029), -0.0105],
                    [x(0.039), -0.0085],
                ],
                0.0005,
            );
        }
    }
    if deep {
        for y in [0.040, 0.048] {
            crease(
                f,
                s,
                &[
                    [-0.026, y],
                    [-0.013, y + 0.001],
                    [0.0, y + 0.0013],
                    [0.013, y + 0.001],
                    [0.026, y],
                ],
                0.00055,
            );
        }
    }
    p
}

/// The older riders' softer jaw (paint slot `skin`; from the 60s): the
/// skin hanging a little over the jaw's edge either side of the chin.
fn soft_jaw(f: &Face) -> Parts {
    let mut p = Parts::new();
    for side in [-1.0f32, 1.0] {
        let (c, d) = f.surface(side * 34f32.to_radians(), -0.084);
        p.slot("skin").ellipsoid(
            c - d * 0.0108,
            Vec3::new(0.012, 0.010, 0.014),
            Quat::IDENTITY,
            3,
            6,
        );
    }
    p
}

/// How a beard grows at a point of the face: its density (0 none … 1
/// full) and how far it stands out of the skin (m).
type Growth = fn(&Face, Vec3, f32, f32) -> (f32, f32);

/// The bare skin round the lips a beard leaves free (m), on every side
/// of both lips, the lower one dropped as far as when speaking.
pub const LIP_MARGIN: f32 = 0.0015;

/// 1 where a beard may grow round the mouth, 0 on the closed lips and
/// [`LIP_MARGIN`] round them.
fn off_lips(f: &Face, q: Vec3) -> f32 {
    smooth((f.from_lips(q, 0.0) - LIP_MARGIN) / 0.003)
}

/// How much of its length a beard has at `q`: short at the lips – also
/// where the lower lip drops to while speaking, so the lip stays in
/// front of it – and full [`LIP_CLEAR`] away.
fn by_lips(f: &Face, q: Vec3) -> f32 {
    smooth(f.from_lips(q, rider::face::LIP_DROP_M) / LIP_CLEAR)
}

/// A beard has its full length this far from the lips (m).
pub const LIP_CLEAR: f32 = 0.008;
/// At the lips a beard is at most this long (m): under the lips' swell.
pub const LIP_SHORT: f32 = 0.0004;

/// The cheek line: 1 below the line from the sideburn down to beside the
/// mouth's corner (lifted by `lift`), fading over `soft` above it.
fn below_cheek_line(f: &Face, q: Vec3, lift: f32, soft: f32) -> f32 {
    let ax = q.x.abs();
    let cheek = -0.041 + (ax - 0.027).max(0.0) * 0.72 + lift;
    // Under the nose the beard reaches up to the nose's base.
    let nose = f.m.nose_base - 0.003;
    let w = smooth((ax - 0.019) / 0.01);
    smooth((nose + (cheek - nose) * w - q.y) / soft)
}

/// 1 above the neck line under the jaw (row height `to`), fading over
/// `soft` below it; and 1 inside the sideburns' angle.
fn above_neck_line(a: f32, h: f32, to: f32, soft: f32) -> f32 {
    smooth((h - to) / soft) * smooth((74f32.to_radians() - a.abs()) / 8f32.to_radians())
}

/// How much of the chin a point is (1 at its front and under it).
fn chin(q: Vec3) -> f32 {
    let d = Vec3::new(q.x / 0.03, (q.y + 0.087) / 0.03, 0.0).length();
    1.0 - smooth(d - 0.2)
}

fn stubble(f: &Face, q: Vec3, a: f32, h: f32) -> (f32, f32) {
    let d = below_cheek_line(f, q, 0.012, 0.014)
        * above_neck_line(a, h, -0.116, 0.012)
        * off_lips(f, q);
    (0.5 * d, 0.0005)
}

fn short_stubble(f: &Face, q: Vec3, a: f32, h: f32) -> (f32, f32) {
    let d = below_cheek_line(f, q, 0.009, 0.010)
        * above_neck_line(a, h, -0.114, 0.010)
        * off_lips(f, q);
    (0.82 * d, 0.0011)
}

fn short_boxed(f: &Face, q: Vec3, a: f32, h: f32) -> (f32, f32) {
    let d =
        below_cheek_line(f, q, 0.0, 0.004) * above_neck_line(a, h, -0.106, 0.005) * off_lips(f, q);
    (d, 0.0035 + 0.002 * chin(q))
}

fn full(f: &Face, q: Vec3, a: f32, h: f32) -> (f32, f32) {
    let d = below_cheek_line(f, q, 0.006, 0.012)
        * above_neck_line(a, h, -0.110, 0.008)
        * off_lips(f, q);
    (d, 0.006 + 0.005 * chin(q))
}

fn goatee(f: &Face, q: Vec3, a: f32, h: f32) -> (f32, f32) {
    let round = Vec3::new(q.x / 0.022, (q.y + 0.084) / 0.024, 0.0).length();
    let d = (1.0 - smooth((round - 0.8) / 0.25))
        * above_neck_line(a, h, -0.104, 0.006)
        * off_lips(f, q);
    (d, 0.006)
}

fn chin_strap(_: &Face, _: Vec3, a: f32, h: f32) -> (f32, f32) {
    // Along the jaw's edge from under one ear to under the other.
    let u = a.abs() / 79f32.to_radians();
    let line = -0.089 + 0.029 * u * u;
    let d = 1.0 - smooth(((h - line).abs() - 0.0045) / 0.003);
    (
        d * smooth((76f32.to_radians() - a.abs()) / 6f32.to_radians()),
        0.003,
    )
}

/// How far the long beard hangs below a point of the chin's and the
/// jaw's front (m): the hair's own weight, not its length off the skin.
fn hang(q: Vec3, h: f32) -> f32 {
    // (Only from the chin's front: behind it the straps meet. From the
    // chin's foremost point down – v2: from higher up, the shell from the
    // lower lip to the hanging hair cut through the chin.)
    let _ = h;
    0.036
        * smooth((-0.082 - q.y) / 0.014)
        * (1.0 - smooth((q.x.abs() - 0.03) / 0.024))
        * smooth((-0.066 - q.z) / 0.018)
}

/// How far a beard's bare vertices lie over the skin (m).
pub const BARE_OVER: f32 = 0.00012;

/// The helmets' straps run over the beards (`crate::helmet` checks it):
/// beside the face, where they come down in front of the ears, and under
/// the jaw, where they meet at the buckle, a beard is at most this long
/// (m) – pressed flat under them.
pub const UNDER_STRAPS: f32 = 0.0015;

/// The share of its length a beard keeps at column angle `a`, row `h`:
/// 1 on the front of the face, 0 where the straps lie.
fn off_straps(a: f32, h: f32) -> f32 {
    (1.0 - smooth((a.abs() - 28f32.to_radians()) / 22f32.to_radians()))
        * smooth((h + 0.089) / 0.010)
}

/// The beards of `ocw_core::character::BEARDS` after "None", in
/// [`rider::opt::BEARD`]'s order.
const BEARDS: [(Growth, bool); 7] = [
    (stubble, false),
    (short_stubble, false),
    (short_boxed, false),
    (full, false),
    (goatee, false),
    (chin_strap, false),
    (full, true),
];

/// A beard (paint slot `facial_hair`): a shell over the face's grid where
/// it grows, standing out of the skin by its length, at its edge in the
/// skin; the vertex colours carry the density. Where it grows – its cells
/// – is decided on `cells` (the shape's male end, 4S F3), so both ends of
/// the slider have the same triangles and the female end is the male
/// one's morph target.
fn beard(f: &Face, (grow, hangs): (Growth, bool), cells: &Face) -> Parts {
    let (nx, ny) = f.size();
    let grows = |face: &Face, i: usize, j: usize| {
        let q = face.vertex(i, j).0 - face.skull;
        grow(face, q, face.a[i], face.h[j])
    };
    let rim = |n: usize| {
        let (i, j) = (n % nx, n / nx);
        i == 0 || j == 0 || i + 1 == nx || j + 1 == ny
    };
    // Where it grows: its cells, on the male end.
    let present: Vec<bool> = (0..nx * ny)
        .map(|n| !rim(n) && grows(cells, n % nx, n / nx).0 >= 0.03)
        .collect();
    // How it grows on this face (nothing outside the cells): its own
    // growth, or – where this face's chin or jaw lies elsewhere and the
    // hair is clear of its lips – the male end's, so a beard keeps its
    // fullness and length across the slider.
    let growth: Vec<(f32, f32)> = (0..nx * ny)
        .map(|n| {
            let (i, j) = (n % nx, n / nx);
            if !present[n] {
                return (0.0, 0.0);
            }
            let (d, thick) = grows(f, i, j);
            let (dm, thick_m) = grows(cells, i, j);
            let q = f.vertex(i, j).0 - f.skull;
            let (d, thick) = if f.from_lips(q, 0.0) >= LIP_MARGIN + 0.0005 && dm > d {
                (dm, thick_m)
            } else {
                (d, thick)
            };
            if d < 0.03 { (0.0, 0.0) } else { (d, thick) }
        })
        .collect();
    // The bare vertices next to the hair lie on the skin; one ring of
    // cells further out the shell goes under it – so the shell's normals
    // where the hair thins out are the skin's (v2: with the shell's edge
    // right there, its own normals showed the grid's cells in steps).
    let dense_at = |i: usize, j: usize| present[j * nx + i];
    let near = |i: usize, j: usize| {
        (i.saturating_sub(1)..(i + 2).min(nx))
            .any(|ii| (j.saturating_sub(1)..(j + 2).min(ny)).any(|jj| dense_at(ii, jj)))
    };
    // The male end's growth (where the hanging hair falls the same at
    // either end of the slider, 4S F3).
    let growth_m: Vec<(f32, f32)> = (0..nx * ny)
        .map(|n| {
            let (d, thick) = grows(cells, n % nx, n / nx);
            if !present[n] || d < 0.03 {
                (0.0, 0.0)
            } else {
                (d, thick)
            }
        })
        .collect();
    // Vertex (i, j) of the shell on face `g` with `(dense, thick)`, and
    // how far its hair falls (m).
    let place_with =
        |g: &Face, i: usize, j: usize, (dense, thick): (f32, f32), hangs: bool| -> (Vec3, f32) {
            let (at, d) = g.vertex(i, j);
            // A beard thins to nothing at its edge. Its bare vertices lie
            // just over the skin, in the skin's colour (v2: under it, the
            // shell met the skin along the grid's cells and the beard's
            // edge showed their steps; now the edge is where the density
            // thins out).
            let q = at - g.skull;
            let lift = if dense > 0.0 {
                let long = thick * smooth(dense * 2.0);
                let flat = long.min(UNDER_STRAPS);
                let long = flat + (long - flat) * off_straps(g.a[i], g.h[j]);
                // Thin hair lies nearly in the skin, so a beard's edge is
                // no step in the light.
                let short = 0.00015 + (LIP_SHORT - 0.00015) * smooth(dense * 3.0);
                short + (long - short).max(0.0) * by_lips(g, q)
            } else if near(i, j) && !(i == 0 || j == 0 || i + 1 == nx || j + 1 == ny) {
                BARE_OVER
            } else {
                -0.0001
            };
            let mut pos = at + d * lift;
            let mut fall = 0.0;
            if hangs && dense > 0.0 {
                // Straight down, and in front of the chin all the way: the
                // shell from the lower lip down to the hanging hair must
                // not cut through the chin (v2: it did, and a band of skin
                // showed across the beard).
                fall = hang(q, g.h[j]) * by_lips(g, q);
                pos.y -= fall;
                let w = smooth(fall / 0.012);
                // (The face's foremost point in this column round here.)
                let front = (j.saturating_sub(3)..(j + 3).min(ny))
                    .map(|k| g.vertex(i, k).0.z)
                    .fold(f32::MAX, f32::min)
                    - 0.005;
                pos.z += (pos.z.min(front) - pos.z) * w;
            }
            (pos, fall)
        };
    let place = |g: &Face, i: usize, j: usize, gr: (f32, f32)| place_with(g, i, j, gr, hangs);
    let place_flat = |g: &Face, i: usize, j: usize, gr: (f32, f32)| place_with(g, i, j, gr, false);
    let mut p = Parts::new();
    grid(
        p.slot("facial_hair"),
        (nx, ny),
        |i, j| {
            let (at, _) = f.vertex(i, j);
            let (dense, _) = growth[j * nx + i];
            let (mut pos, _) = place(f, i, j, growth[j * nx + i]);
            if hangs && !std::ptr::eq(f, cells) {
                // The hanging hair falls as at the male end (4S F3): the
                // male end's fall – down, and forward off the chin – moved
                // onto this face's shell, so it hangs as long and is no
                // shorter where the chin lies higher.
                let g = growth_m[j * nx + i];
                let (male, fall) = place(cells, i, j, g);
                if fall > 0.0 {
                    let (flat, _) = place_flat(cells, i, j, g);
                    let (mine, _) = place_flat(f, i, j, growth[j * nx + i]);
                    pos = mine + (male - flat);
                }
            }
            (pos, hair_rgba(f, at, dense))
        },
        |i, j| f.vertex(i, j).1,
        |i, j| {
            [(0, 0), (1, 0), (0, 1), (1, 1)]
                .iter()
                .any(|(di, dj)| near(i + di, j + dj))
        },
    );
    let shell = p.slot("facial_hair");
    for ((n, pos), c) in shell
        .normals
        .iter_mut()
        .zip(&shell.positions)
        .zip(&shell.colors)
    {
        let skin = skin_normal(*pos - f.skull, *n);
        *n = skin.lerp(*n, smooth(c[0] * 2.0)).normalize_or(*n);
    }
    p
}

/// A moustache (paint slot `facial_hair`): a shell on the upper lip
/// between the nose's base and the lip's red, `style` an index into
/// [`rider::opt::MOUSTACHE`] (classic, chevron, handlebar, horseshoe,
/// pencil).
fn moustache(f: &Face, style: usize) -> Parts {
    // Half width, thickness, how far it hangs over the lip's red, and
    // how far up it reaches (a share of the way to the nose's base).
    let (half, thick, over, reach) = match style {
        0 => (0.027, 0.0030, 0.0005, 1.0),
        1 => (0.031, 0.0045, 0.0028, 1.0),
        2 => (0.040, 0.0030, 0.0005, 1.0),
        3 => (0.0295, 0.0032, 0.0008, 1.0),
        _ => (0.026, 0.0012, -0.0006, 0.32),
    };
    const COLS: usize = 13;
    let mut p = Parts::new();
    grid(
        p.slot("facial_hair"),
        (COLS, 4),
        |m, k| {
            let u = m as f32 / (COLS - 1) as f32 * 2.0 - 1.0;
            let x = u * half;
            let t = (x / f.m.mouth_half).clamp(-1.0, 1.0);
            let top_lip = f.lip_lines(t).0;
            let bottom = top_lip + 0.0006 - over;
            // Up to under the nose at the middle, lower towards the ends.
            let roof = f.m.nose_base - 0.0015 - 0.006 * u * u;
            let mut top = bottom + (roof - bottom).max(0.0015) * reach;
            let mut low = bottom;
            if style == 2 {
                // The handlebar's ends sweep out and up.
                let end = smooth((u.abs() - 0.62) / 0.38);
                top += 0.009 * end * end;
                low += 0.0085 * end * end + 0.0012 * end;
            }
            let v = [0.0, 0.3, 0.72, 1.0][k];
            let y = top + (low - top) * v;
            // Bare and in the skin all round: its open edge is never seen.
            let ends = smooth((1.0 - u.abs()) / 0.22);
            let dense = [0.0, 1.0, 1.0, 0.0][k] * ends;
            let lift = if dense > 0.0 {
                [0.0, thick, thick * 0.9, 0.0][k] * (0.3 + 0.7 * ends)
            } else {
                -0.0004
            };
            let (at, d) = f.on(x, y);
            (at + d * lift, hair_rgba(f, at, dense))
        },
        |_, _| Vec3::NEG_Z,
        |_, _| true,
    );
    if style == 3 {
        // The horseshoe's bars down beside the mouth to the jaw.
        for side in [-1.0f32, 1.0] {
            grid(
                p.slot("facial_hair"),
                (4, 7),
                |m, k| {
                    let v = k as f32 / 6.0;
                    let y = -0.047 - 0.042 * v;
                    let x = side * (0.0245 + [0.0, 0.003, 0.0065, 0.0095][m] - 0.004 * v * v);
                    // Below the chin's height the bar keeps its angle
                    // round the jaw.
                    let (at, d) = f.surface(f.angle(x, y), y);
                    let inner = (m == 1 || m == 2) && k > 0 && k < 6;
                    let end = smooth((1.0 - v) / 0.3);
                    let dense = if inner { 0.3 + 0.7 * end } else { 0.0 };
                    let lift = if inner {
                        0.0030 * (0.3 + 0.7 * end)
                    } else {
                        -0.0004
                    };
                    (at + d * lift, hair_rgba(f, at, dense))
                },
                |_, _| Vec3::NEG_Z,
                |_, _| true,
            );
        }
    }
    p
}

/// The ears (paint slot `skin`): a shell tilted out of the head, behind
/// the glasses' temples, under the helmet's straps.
fn ears(f: &Face, s: &mut Shape) {
    // A recessed bowl, a raised rim and a lobe that turns into the skull.
    // Seven points per turn cost fewer triangles than the oval they replace.
    const N: usize = 8;
    let (c, r) = (rider::face::EAR, rider::face::EAR_RADII);
    for side in [-1.0f32, 1.0] {
        let centre = f.skull + Vec3::new(side * c[0], c[1], c[2]);
        let mut points = vec![centre - Vec3::Y * 0.001];
        let mut colours = vec![[0.68, 0.48, 0.44, 1.0]];
        let mut tris = Vec::new();
        for (row, (scale, relief, shade)) in
            [(0.42, 0.34, 0.78), (0.83, 0.88, 1.0), (1.0, -1.75, 0.91)]
                .into_iter()
                .enumerate()
        {
            // The helix turns back into the head.
            if row == 2 {
                points.extend_from_within(1 + N..);
                colours.extend_from_within(1 + N..);
            }
            let start = points.len();
            for i in 0..N {
                let (z, y) = (side * (i as f32 + 0.4) * 2.0 * PI / N as f32).sin_cos();
                // The temples cross above, the two helmet straps
                // straddle the helix. The rim leans away from both.
                let h = y * scale;
                // The top folds back into the hairline, the lobe
                // tapers into the jaw. From in front the rim shows
                // most at mid height and leans towards the cheek.
                let depth = z * (0.84 + 0.14 * y) + 0.15 * y + 0.10 * relief;
                let x = relief + (0.21 * z + 0.15 * y) * scale - 1.27 * h * h;
                points.push(centre + Vec3::new(side * r[0] * x, r[1] * h, r[2] * depth * scale));
                colours.push([shade, shade * 0.89, shade * 0.84, 1.0]);
                let at = (start + i) as u32;
                let next = (start + (i + 1) % N) as u32;
                if row == 0 {
                    tris.push([0, at, next]);
                } else {
                    tris.push([at - N as u32, at, next]);
                    tris.push([at - N as u32, next, next - N as u32]);
                }
            }
        }
        let first = s.positions.len();
        s.add_smooth(&points, &tris);
        // Roll the outer lip into the temple. The two sides of the
        // crease must agree at the crest of the helix.
        for i in 0..N {
            let outer = first + 1 + N + i;
            let back = outer + N;
            let rim = (s.normals[outer] + s.normals[back]).normalize_or(s.normals[outer]);
            s.normals[outer] = rim;
            s.normals[back] = rim;
        }
        s.colour_from(first, |i| colours[i]);
    }
}

/// How far the blink lids ([`Set::lids`]) are turned up about the eyes'
/// centres at rest (rad, about +x: up): into the head, under the upper
/// lids' skin. A blink turns them down to 0, closed.
pub const LID_OPEN: f32 = 1.24;

/// The centres of the eyes (the left, −x, first): what the blink lids
/// turn about (rest-pose model coordinates; the same on every shape).
pub fn eye_centre(side: usize) -> Vec3 {
    eye_centres(rider::skull_centre())[side.min(1)].0
}

/// The upper lids that close for a blink (4N Q33 (b); paint slot `skin`),
/// one per eye (the left, −x, first), built closed: from just under the
/// lower lid's edge to just under the upper lid's, on the eye's sphere a
/// little inside the lids' skin – so it slides out from under the upper
/// lid and in under the lower one –, the lash line darker along its lower
/// edge. Model coordinates; the node holding it turns it up by
/// [`LID_OPEN`] about [`eye_centre`] at rest.
fn blink_lids(f: &Face) -> [Parts; 2] {
    const N: usize = 6;
    eye_centres(f.skull).map(|(c, side)| {
        let mut p = Parts::new();
        grid(
            p.slot("skin"),
            (N + 1, 4),
            |m, k| {
                let t = -1.0 + 2.0 * m as f32 / N as f32;
                let (up, down) = f.lid_edges(t);
                let (lo, hi) = (down - LID_TUCK, up + LID_TUCK + 0.0007);
                // (Rows close enough that the flat cells stay over the
                // eye's sphere: the iris and the glint never show
                // through the closed lid.)
                let v = [0.0, 0.15, 0.55, 1.0][k];
                // Follow the opening through the face morph. A fixed
                // extra width can emerge at the corner during the blink.
                let px = t * f.eye_half();
                let p = ball(c, side, px, lo + (hi - lo) * v, BLINK_R);
                let shade = [0.45, 0.93, 1.0, 0.96][k];
                let [r, g, b, _] = skin_colour(f, p);
                (p, [r * shade, g * shade, b * shade, 1.0])
            },
            |_, _| Vec3::NEG_Z,
            |_, _| true,
        );
        p
    })
}

/// The blink lid's sphere round the eye's centre (m): between the eye's
/// glint and the lids' skin.
pub const BLINK_R: f32 = at::BALL + at::LID - 0.0001;
/// How far the closed blink lid reaches under the lower and the upper
/// lid's edge (m).
pub const LID_TUCK: f32 = 0.0009;

/// Every part of the near model's face, in model coordinates.
#[derive(Debug, Clone)]
pub struct Set {
    /// The [`rider::FACE`] node: the skin, the eyes, the lids, the brows,
    /// the ears, the nostrils.
    pub face: Parts,
    /// The blink lids (the left eye's first), closed ([`blink_lids`]).
    pub lids: [Parts; 2],
    /// The [`rider::LIPS`] node (the upper lip, the mouth's inside) and
    /// the [`rider::LIP_LOWER`] node.
    pub lips: (Parts, Parts),
    /// [`rider::opt::FACE_LINES`] and [`rider::opt::FACE_JAW`].
    pub lines: [Parts; 2],
    pub soft_jaw: Parts,
    /// [`rider::opt::BEARD`] and [`rider::opt::MOUSTACHE`].
    pub beards: Vec<Parts>,
    pub moustaches: Vec<Parts>,
    /// The eyeliner (4S F3, [`liner`]).
    pub liner: Parts,
}

/// The Classic face's parts (built once per process).
pub fn set() -> &'static Set {
    set_of(0)
}

/// Face shape `k`'s parts (an index into [`CASTS`]; past the list:
/// Classic), built once per process: the male end, the face as drawn
/// before.
pub fn set_of(k: usize) -> &'static Set {
    set_of_end(k, false)
}

/// Face shape `k`'s parts at its female end (4S F3): the same parts with
/// the same triangles, moved – the morph target of [`set_of`]'s.
pub fn target(k: usize) -> &'static Set {
    set_of_end(k, true)
}

/// Face shape `k`'s parts at the female (`true`) or the male end of the
/// slider (4S F3), built once per process.
pub fn set_of_end(k: usize, female: bool) -> &'static Set {
    static SETS: [OnceLock<Set>; 2 * SHAPES] = [const { OnceLock::new() }; 2 * SHAPES];
    let k = if k < SHAPES { k } else { 0 };
    SETS[2 * k + usize::from(female)].get_or_init(|| {
        let f = Face::of_end(k, female);
        let cells = Face::of(k);
        let mut face = Parts::new();
        skin(f, face.slot("skin"));
        ears(f, face.slot("skin"));
        eyes(f, &mut face);
        brows(f, face.slot("hair"));
        nostrils(f, face.slot("eye"));
        Set {
            face,
            lids: blink_lids(f),
            lips: lips(f),
            lines: [lines(f, false), lines(f, true)],
            soft_jaw: soft_jaw(f),
            beards: BEARDS.iter().map(|g| beard(f, *g, cells)).collect(),
            moustaches: (0..5).map(|k| moustache(f, k)).collect(),
            liner: liner(f),
        }
    })
}

/// The nodes of face shape `face` in the rider `model` that carry its
/// female end as a morph target (4S F3): the face, its lips, blink lids,
/// lines, softer jaw and eyeliner, and its facial hair – what a look on
/// the slider bakes (`Primitive::morphed`, N8).
pub fn morph_nodes(model: &crate::model::Model, face: u8) -> Vec<usize> {
    let f = rider::face_nodes(face);
    let names: Vec<&str> = [f.features, f.lips, f.lip_lower, f.jaw, f.liner]
        .into_iter()
        .chain(f.lids)
        .chain(f.lines)
        .chain(f.beards)
        .chain(f.moustaches)
        .collect();
    names
        .into_iter()
        .filter_map(|n| model.node(n))
        .filter(|i| {
            model.nodes[*i]
                .primitives
                .iter()
                .any(|p| !p.targets.is_empty())
        })
        .collect()
}

/// The centre of the mouth on the Classic face's skin (rest-pose model
/// coordinates): the origin of the [`rider::LIPS`] node.
pub fn mouth() -> Vec3 {
    mouth_of(0)
}

/// The centre of the mouth on face shape `k`'s skin: the origin of its
/// lips' node.
pub fn mouth_of(k: usize) -> Vec3 {
    Face::of(k).on(0.0, at::MOUTH_Y).0
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::rider_split::{BEARD_BUDGET, MOUSTACHE_BUDGET};

    fn shape<'a>(p: &'a Parts, slot: &str) -> &'a Shape {
        p.shapes()
            .find(|(s, _)| *s == slot)
            .unwrap_or_else(|| panic!("no {slot}"))
            .1
    }

    /// The face `k` of the tests: the shapes' male ends (`0 .. SHAPES`),
    /// then their female ends (`SHAPES .. 2 SHAPES`; 4S F3).
    fn face_end(k: usize) -> &'static Face {
        Face::of_end(k % SHAPES, k >= SHAPES)
    }

    /// The parts of [`face_end`]`(k)`.
    fn set_end(k: usize) -> &'static Set {
        set_of_end(k % SHAPES, k >= SHAPES)
    }

    /// The vertices on an open edge of `s` (an edge of one triangle only).
    fn open_edge(s: &Shape) -> Vec<usize> {
        let mut edges: HashMap<(u32, u32), u32> = HashMap::new();
        for t in s.indices.chunks(3) {
            for k in 0..3 {
                let (a, b) = (t[k], t[(k + 1) % 3]);
                *edges.entry((a.min(b), a.max(b))).or_default() += 1;
            }
        }
        let mut out: Vec<usize> = edges
            .into_iter()
            .filter(|(_, n)| *n == 1)
            .flat_map(|((a, b), _)| [a as usize, b as usize])
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// The same face every time, on every machine: built twice, bit for
    /// bit the same; every number finite.
    #[test]
    fn the_face_is_built_the_same_every_time() {
        let (a, b) = (Face::build(0, false), Face::build(0, false));
        assert_eq!(a.r.len(), a.a.len() * a.h.len());
        assert!(a.r.iter().all(|r| r.is_finite() && *r > 0.02 && *r < 0.16));
        let bits = |f: &Face| f.r.iter().map(|r| r.to_bits()).collect::<Vec<_>>();
        assert_eq!(bits(&a), bits(&b));
        let again = beard(&a, BEARDS[3], &a);
        let set = set();
        let (x, y) = (
            shape(&again, "facial_hair"),
            shape(&set.beards[3], "facial_hair"),
        );
        assert_eq!(x.positions, y.positions);
        assert_eq!(x.colors, y.colors);
        assert_eq!(x.indices, y.indices);
    }

    /// The proportions of a face (4N *Faces*, *Research*): the head about
    /// five eyes wide with about one eye between the eyes; the nose's
    /// wings under the inner corners; the nose's base half-way from the
    /// brows to the chin; the mouth a third of the way from the nose to
    /// the chin, its corners under the irises; the upper lid over the top
    /// of the iris, the lower at its bottom; the lower lip fuller.
    #[test]
    fn the_face_has_a_faces_proportions() {
        use at::*;
        let eye = 2.0 * EYE_HALF_WIDTH;
        let head = 2.0 * rider::SKULL_RADII[0];
        assert!((4.6..5.6).contains(&(head / eye)), "{}", head / eye);
        let between = 2.0 * (EYE[0] - EYE_HALF_WIDTH);
        assert!((0.9..1.25).contains(&(between / eye)), "{}", between / eye);
        assert!((0.058..0.068).contains(&(2.0 * EYE[0])));
        assert!((NOSE_HALF_WIDTH - (EYE[0] - EYE_HALF_WIDTH)).abs() < 0.002);
        let mid = (BROW_Y + CHIN_Y) / 2.0;
        assert!((NOSE_BASE_Y - mid).abs() < 0.003, "{NOSE_BASE_Y} vs {mid}");
        let third = (NOSE_BASE_Y - MOUTH_Y) / (NOSE_BASE_Y - CHIN_Y);
        assert!((0.3..0.4).contains(&third), "{third}");
        const { assert!(MOUTH_HALF_WIDTH > EYE[0] - IRIS - 0.001 && MOUTH_HALF_WIDTH < EYE[0]) };
        assert!((0.001..0.0025).contains(&(IRIS - LID_UP)));
        assert!((0.0..0.001).contains(&(IRIS - LID_DOWN)));
        assert!((1.3..1.65).contains(&(LIP_DOWN / LIP_UP)));
        const { assert!(PUPIL < IRIS / 2.0 && IRIS < LID_UP + LID_DOWN) };
        // The mouth and the eyes where the model's constants say.
        let mouth = mouth() - rider::skull_centre();
        assert!(
            mouth.distance(Vec3::from(rider::face::MOUTH)) < 1e-3,
            "{mouth}"
        );
        assert_eq!(rider::face::EYE[..2], EYE);
    }

    /// No holes, no fold, nothing fighting the head's own skin: the
    /// face's rim lies under the skull and the neck as drawn, every other
    /// vertex over them, and every triangle of the grid faces out of the
    /// head. And it is a face: the nose is its foremost part, well in
    /// front of the lips; the brows stand in front of the eyes, the eyes'
    /// fronts in front of the skin of their sockets.
    #[test]
    fn the_faces_skin_is_closed_onto_the_head() {
        for k in 0..2 * SHAPES {
            closed_onto_the_head(k);
        }
    }

    #[test]
    fn both_brows_follow_the_skin_throughout_the_morph() {
        for k in 0..SHAPES {
            let face = |female, slot| shape(&set_of_end(k, female).face, slot);
            let line = |female| {
                let s = face(female, "hair");
                // The two feathered edges are fainter than the arch.
                s.positions
                    .iter()
                    .zip(&s.colors)
                    .filter(|(_, c)| c[0] >= 0.3)
                    .map(|(&p, _)| p)
                    .collect::<Vec<_>>()
            };
            let (a, b) = (line(false), line(true));
            assert_eq!(a.len(), b.len());
            assert!(a.len() >= 12);
            for t in [0.0, 0.25, 0.5, 0.75, 1.0] {
                let skin: Vec<_> = face(false, "skin")
                    .tris()
                    .zip(face(true, "skin").tris())
                    .map(|(p, q)| [0, 1, 2].map(|i| p[i].lerp(q[i], t)))
                    .collect();
                let arch: Vec<_> = a.iter().zip(&b).map(|(p, q)| p.lerp(*q, t)).collect();
                for pair in arch.windows(2) {
                    if pair[0].x.signum() != pair[1].x.signum() {
                        continue;
                    }
                    // Old arches cut through the face between vertices.
                    for step in 0..=8 {
                        let p = pair[0].lerp(pair[1], step as f32 / 8.0);
                        let depth =
                            ray_last_hit(Vec3::new(p.x, p.y, 0.0), Vec3::NEG_Z, &skin).unwrap();
                        let lift = -p.z - depth;
                        assert!(
                            (0.00005..0.0025).contains(&lift),
                            "face {k}, {t}, {p}, {lift}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn the_bare_edge_of_a_beard_matches_the_colour_of_the_cheek() {
        for k in 0..2 * SHAPES {
            let set = set_end(k);
            let skin = shape(&set.face, "skin");
            for beard in &set.beards {
                let hair = shape(beard, "facial_hair");
                let mut bare = 0;
                for (p, c) in hair.positions.iter().zip(&hair.colors) {
                    if c[0] != 0.0 {
                        continue;
                    }
                    // A bare vertex is offset from the matching skin
                    // vertex only by the thickness of the shell.
                    let i = skin
                        .positions
                        .iter()
                        .position(|v| v.distance(*p) < 0.00015)
                        .unwrap();
                    let [r, g, b, _] = skin.colors[i];
                    let shaded = Vec3::splat(c[1]) - c[2] * Vec3::new(0.0, 1.0, 0.87);
                    assert!(
                        shaded.distance(Vec3::new(r, g, b)) < 0.0001,
                        "face {k}, {p}"
                    );
                    bare += 1;
                }
                assert!(bare > 0);
            }
        }
    }

    #[test]
    fn nostrils_follow_the_surface_throughout_the_face_morph() {
        for k in 0..SHAPES {
            let build = |female| {
                let f = Face::of_end(k, female);
                let mut front = Shape::default();
                let mut marks = Shape::default();
                skin(f, &mut front);
                nostrils(f, &mut marks);
                (front, marks)
            };
            let (a, left) = build(false);
            let (b, right) = build(true);
            assert_eq!(a.indices, b.indices);
            assert_eq!(left.indices, right.indices);
            assert!(!left.indices.is_empty());
            for t in [0.0, 0.5, 1.0] {
                let blend = |(p, q): ([Vec3; 3], [Vec3; 3])| [0, 1, 2].map(|i| p[i].lerp(q[i], t));
                let skin: Vec<_> = a.tris().zip(b.tris()).map(blend).collect();
                for [u, v, w] in left.tris().zip(right.tris()).map(blend) {
                    // A flat mark can float above the wing at the bottom
                    // and disappear under the tip at the top.
                    for p in [u, v, w, (u + v + w) / 3.0, (v + w) * 0.5] {
                        let o = Vec3::new(p.x, p.y, 0.0);
                        let depth = ray_last_hit(o, Vec3::NEG_Z, &skin).unwrap();
                        let lift = -p.z - depth;
                        assert!(
                            (0.0001..0.0005).contains(&lift),
                            "face {k}, {t}, {p}, {lift}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn the_underside_of_the_jaw_rises_at_both_sides_of_the_throat() {
        for k in 0..2 * SHAPES {
            let face = face_end(k);
            let (cols, rows) = face.size();
            // The very last row is buried. The contour just before
            // that used to run level for the whole width of the jaw.
            let y = |i| face.vertex(i, rows - 2).0.y;
            let centre = y(cols / 2);
            for (inside, outside) in [(4, 1), (cols - 5, cols - 2)] {
                let cheek = y(outside);
                assert!(centre < y(inside) && y(inside) < cheek, "face {k}");
                assert!(cheek - centre > 0.003, "face {k}: {}", cheek - centre);
            }
        }
    }

    #[test]
    fn the_whole_face_rim_tucks_inside_the_head_even_without_the_neck() {
        // This rim must move with the head, not rely on the neck to
        // hide it. The skull is convex: every vertex of the rim inside
        // means every edge stays inside however the rider looks around.
        let mut skull = Shape::default();
        let c = rider::skull_centre();
        rider::skull_skin(&mut skull, c, Detail::High);
        let tris: Vec<_> = skull.tris().collect();
        for k in 0..2 * SHAPES {
            let face = face_end(k);
            let (cols, rows) = face.size();
            for j in 0..rows {
                for i in 0..cols {
                    if i != 0 && j != 0 && i + 1 != cols && j + 1 != rows {
                        continue;
                    }
                    let v = face.vertex(i, j).0 - c;
                    let radius = ray_last_hit(c, v.normalize(), &tris).expect("skull");
                    assert!(
                        v.length() < radius,
                        "face {k}, column {i}, row {j}: {v}, {radius}"
                    );
                }
            }
        }
    }

    fn closed_onto_the_head(k: usize) {
        let f = face_end(k);
        let mut drawn = Shape::default();
        rider::skull_skin(&mut drawn, f.skull, Detail::High);
        rider::neck_skin(&mut drawn, Detail::High);
        let drawn: Vec<[Vec3; 3]> = drawn.tris().collect();
        let (nx, ny) = f.size();
        for j in 0..ny {
            for i in 0..nx {
                let (o, d) = f.ray(f.a[i], f.h[j]);
                let skin = ray_last_hit(o, d, &drawn).expect("the head");
                let over = f.r[j * nx + i] - skin;
                if i == 0 || j == 0 || i + 1 == nx || j + 1 == ny {
                    assert!((-RIM_UNDER_JAW - 1e-6..=-RIM_UNDER + 1e-6).contains(&over));
                } else {
                    assert!(over >= OVER - 1e-6, "({i}, {j}): {over}");
                    assert!(over < 0.05, "({i}, {j}): {over}");
                }
            }
        }
        for j in 0..ny - 1 {
            for i in 0..nx - 1 {
                let p = |di: usize, dj: usize| f.vertex(i + di, j + dj).0;
                let d = f.vertex(i, j).1 + f.vertex(i + 1, j + 1).1;
                for [a, b, c] in [[p(0, 0), p(1, 0), p(0, 1)], [p(1, 0), p(1, 1), p(0, 1)]] {
                    // (Columns run towards +x, rows down.)
                    let n = (b - a).cross(c - a);
                    assert!(n.dot(d) > 0.0, "cell ({i}, {j}) folds");
                }
            }
        }
        let z = |x: f32, y: f32| f.on(x, y).0.z - f.skull.z;
        let foremost = (0..40)
            .map(|k| z(0.0, at::BROW_Y - k as f32 * 0.003))
            .fold(f32::MAX, f32::min);
        let nose = z(0.0, f.m.nose_base + 0.008);
        assert!(
            nose < foremost + 0.002,
            "the nose's tip: {nose} vs {foremost}"
        );
        assert!(nose < z(0.0, at::MOUTH_Y) - 0.008, "in front of the lips");
        assert!(nose < z(0.0, at::EYE[1]) - 0.012, "the bridge lies back");
        let brow = z(at::EYE[0], at::BROW_Y);
        // (The female end's brow ridge is smaller, 4S F3.)
        let ridge = if f.is_female() { 0.0008 } else { 0.002 };
        assert!(
            brow < at::LID_FRONT - ridge,
            "the brow over the eye: {brow} (face {k})"
        );
        for side in [-1.0, 1.0] {
            let socket = z(side * at::EYE[0], at::EYE[1]);
            assert!(socket > at::LID_FRONT + 0.0008, "{socket}");
        }
    }

    /// The eyes: per eye a white, an iris with a black pupil at its
    /// middle and a dark rim, a glint in front of it and a lash line; the
    /// eye's surface stands out of the socket's skin everywhere in the lid
    /// opening, and the lids run from their edges into the skin (their
    /// outer vertices under it).
    #[test]
    fn the_eyes_have_whites_irises_pupils_and_lids() {
        for k in 0..2 * SHAPES {
            eyes_of(k);
        }
    }

    fn eyes_of(k: usize) {
        let f = face_end(k);
        let face = &set_end(k).face;
        let iris = shape(face, "iris");
        let per_eye = iris.positions.len() / 2;
        for (k, (c, side)) in eye_centres(f.skull).into_iter().enumerate() {
            let pts = &iris.positions[k * per_eye..(k + 1) * per_eye];
            let cols = &iris.colors[k * per_eye..(k + 1) * per_eye];
            let pupil = pts[0] - f.skull;
            assert!((pupil.x - side * at::EYE[0]).abs() < 1e-5, "{pupil}");
            assert!((pupil.y - at::EYE[1]).abs() < 1e-5, "{pupil}");
            assert!(
                (pupil.z - (at::LID_FRONT + at::LID)).abs() < 5e-4,
                "{pupil}"
            );
            assert!(cols[0][0] < 0.05, "a black pupil");
            assert!(cols.iter().any(|c| c[0] > 0.95), "the iris in its colour");
            let rim = cols[per_eye - 1][0];
            assert!((0.2..0.6).contains(&rim), "a dark rim: {rim}");
            for p in pts {
                let r = Vec3::new(p.x - pts[0].x, p.y - pts[0].y, 0.0).length();
                assert!(r < at::IRIS + 1e-5);
            }
            // The opening: the eye's surface out of the socket.
            for m in 0..=8 {
                let t = -0.9 + 1.8 * m as f32 / 8.0;
                let (up, down) = lid_edges(t);
                for v in [0.1, 0.5, 0.9] {
                    let y = down + (up - down) * v;
                    let p = ball(c, side, t * at::EYE_HALF_WIDTH, y, at::BALL);
                    let over = f.over(p);
                    assert!(over > 0.0003, "eye {side} at {t}, {v}: {over}");
                }
            }
        }
        let white = shape(face, "eye_white");
        assert!(white.colors.iter().all(|c| c[0] <= 1.0 && c[0] > 0.3));
        assert!(white.colors.iter().any(|c| c[0] < 0.7), "the lid's shadow");
        let glint = shape(face, "eye_glint");
        assert_eq!(glint.triangles(), 12);
        let front = |s: &Shape| s.positions.iter().map(|p| p.z).fold(f32::MAX, f32::min);
        assert!(front(glint) < front(iris), "the glint on the iris");
        assert!(shape(face, "eye").triangles() >= 24, "lash lines, nostrils");
        // The lids' skin joins the face: their rims lie in the skin.
        let skin = shape(face, "skin");
        let (nx, ny) = f.size();
        let rest = &skin.positions[nx * ny..];
        assert!(rest.iter().any(|p| f.over(*p) < -0.0003), "lid rims");
    }

    /// The lips: a cupid's bow (the upper lip's edge dips at the middle
    /// between two peaks), a fuller lower lip, the corners thin; both lips
    /// lie in the skin at their outer edges and swell out of it; where
    /// they meet they are darker; the dark inside lies on the skin behind
    /// the closed lower lip and reaches as far down as the lip drops.
    #[test]
    fn the_lips_have_a_bow_and_lie_in_the_skin() {
        for k in 0..2 * SHAPES {
            lips_of(k);
        }
        // Fine has the fullest lips, Square the thinnest.
        let height = |k: usize| {
            let (top, _, bottom) = Face::of(k).lip_lines(0.2);
            top - bottom
        };
        assert!(height(1) > height(0) * 1.15 && height(2) < height(0) * 0.92);
        assert_eq!(lip_lines(0.3), Face::get().lip_lines(0.3));
    }

    fn lips_of(k: usize) {
        let f = face_end(k);
        let (top0, line0, bottom0) = f.lip_lines(0.0);
        let (peak, _, _) = f.lip_lines(0.2);
        assert!(peak > top0 + 0.0007, "the bow: {peak} vs {top0}");
        assert!(((line0 - bottom0) - f.m.lip_down).abs() < 1e-6);
        let (corner_top, corner_line, corner_bottom) = f.lip_lines(1.0);
        assert!(corner_top - corner_bottom < 0.0015 && corner_line > line0);
        let (upper, lower) = &set_end(k).lips;
        for (lip, swell) in [
            (shape(upper, "lips"), 0.0015),
            (shape(lower, "lips"), 0.002),
        ] {
            let over: Vec<f32> = lip.positions.iter().map(|p| f.over(*p)).collect();
            let most = over.iter().copied().fold(f32::MIN, f32::max);
            assert!((swell..0.0035).contains(&most), "{most}");
            for i in open_edge(lip) {
                assert!(over[i] < 0.0009, "an edge {} mm out", over[i] * 1e3);
            }
            assert!(lip.colors.iter().any(|c| c[0] < 0.6), "dark at the line");
            let wide = f.m.mouth_half + 1e-3;
            assert!(
                lip.positions
                    .iter()
                    .all(|p| (p.x - f.skull.x).abs() <= wide)
            );
        }
        let inside = shape(upper, "eye");
        let lowest = inside
            .positions
            .iter()
            .map(|p| p.y)
            .fold(f32::MAX, f32::min)
            - f.skull.y;
        assert!(lowest < line0 - rider::face::LIP_DROP_M, "{lowest}");
        for p in &inside.positions {
            let over = f.over(*p);
            assert!((0.0..0.0004).contains(&over), "{over}");
            let q = *p - f.skull;
            let t = q.x / f.m.mouth_half;
            let (_, line, bottom) = f.lip_lines(t);
            assert!(q.y < line + 0.0005 && q.y > bottom + 0.0005, "{q}");
        }
    }

    /// The beards and moustaches (near model): each is a shell whose open
    /// edges are bare (density 0) and lie in the skin – no hard edge, no
    /// floating shell –, whose hair stands out of the skin, never within
    /// [`LIP_MARGIN`] of the lips' red (moustaches may hang over the upper
    /// lip's edge) and at most [`LIP_SHORT`] long where the lower lip
    /// drops while speaking; mirrored left to right; in its budget; and
    /// each style is what its name says.
    #[test]
    fn the_facial_hair_thins_into_the_skin() {
        for k in 0..2 * SHAPES {
            facial_hair_of(k);
        }
    }

    fn facial_hair_of(k: usize) {
        let f = face_end(k);
        let set = set_end(k);
        let hairy = |p: &Parts| -> Vec<(Vec3, f32)> {
            let s = shape(p, "facial_hair");
            assert_eq!(s.colors.len(), s.positions.len());
            s.positions
                .iter()
                .map(|p| *p - f.skull)
                .zip(s.colors.iter().map(|c| c[0]))
                .collect()
        };
        for (k, (name, part)) in rider::opt::BEARD
            .iter()
            .zip(&set.beards)
            .chain(rider::opt::MOUSTACHE.iter().zip(&set.moustaches))
            .enumerate()
        {
            let beard = k < 7;
            let s = shape(part, "facial_hair");
            let budget = if beard {
                BEARD_BUDGET
            } else {
                MOUSTACHE_BUDGET
            };
            assert!(
                (60..=budget).contains(&s.triangles()),
                "{name}: {}",
                s.triangles()
            );
            let pts = hairy(part);
            assert!(pts.iter().all(|(_, d)| (0.0..=1.0).contains(d)), "{name}");
            for i in open_edge(s) {
                assert!(pts[i].1 == 0.0, "{name}: hair on an open edge");
                let over = f.over(s.positions[i]);
                assert!(over < 0.0, "{name}: an open edge {} mm out", over * 1e3);
            }
            for (q, d) in &pts {
                if *d == 0.0 {
                    continue;
                }
                let over = f.over(*q + f.skull);
                assert!(
                    over > 0.0001,
                    "{name}: hair {} mm in the skin at {q}",
                    -over * 1e3
                );
                assert!(over < 0.07, "{name}");
                if beard {
                    assert!(
                        f.from_lips(*q, 0.0) >= LIP_MARGIN,
                        "{name}: on the lips at {q}"
                    );
                    if f.from_lips(*q, rider::face::LIP_DROP_M) < 5e-4 {
                        assert!(over < LIP_SHORT + 2e-4, "{name}: {over} at the lips");
                    }
                } else if q.x.abs() < 0.012 {
                    assert!(q.y < f.m.nose_base, "{name}: under the nose");
                }
                // Mirrored.
                let twin = pts.iter().any(|(o, e)| {
                    (o.x + q.x).abs() < 1e-5 && (o.y - q.y).abs() < 1e-5 && (e - d).abs() < 1e-4
                });
                assert!(twin, "{name}: no twin of {q}");
            }
        }
        let most = |k: usize| {
            hairy(&set.beards[k])
                .iter()
                .map(|p| p.1)
                .fold(0.0, f32::max)
        };
        assert!(
            (0.3..=0.55).contains(&most(0)),
            "stubble is thin: {}",
            most(0)
        );
        assert!((0.6..=0.85).contains(&most(1)), "{}", most(1));
        for k in 2..7 {
            assert!(most(k) > 0.99, "{}: {}", rider::opt::BEARD[k], most(k));
        }
        let dense = |k: usize| -> Vec<Vec3> {
            hairy(&set.beards[k])
                .into_iter()
                .filter(|p| p.1 > 0.5)
                .map(|p| p.0)
                .collect()
        };
        assert!(
            dense(4)
                .iter()
                .all(|q| q.x.abs() < 0.03 && q.y < at::MOUTH_Y),
            "the goatee on the chin"
        );
        assert!(
            dense(5)
                .iter()
                .all(|q| q.y < at::MOUTH_Y - 0.012 || q.x.abs() > 0.045),
            "the chin strap keeps to the jaw"
        );
        assert!(dense(5).iter().any(|q| q.x > 0.05) && dense(5).iter().any(|q| q.x.abs() < 0.01));
        let low = |k: usize| dense(k).iter().map(|q| q.y).fold(f32::MAX, f32::min);
        assert!(
            low(6) < low(3) - 0.012,
            "{k}: the long beard hangs: {} vs {}",
            low(6),
            low(3)
        );
        // The cheeks' upper part, the nose and the eyes stay bare.
        for k in 0..7 {
            assert!(dense(k).iter().all(|q| q.y < at::EYE[1] - 0.012), "{k}");
        }
    }

    /// The face shapes (4N Q35 (b)): five, in the order and with the ids
    /// of `ocw_core::character::FACES`; each its own face (somewhere more
    /// than 2 mm from Classic's), mirrored; exactly the Classic face where
    /// the hair lies on the head's skin and never out of it under the jaw,
    /// where the helmets' straps and buckle are fitted to it; and each
    /// what its name says – the square jaw the widest, the fine one the
    /// narrowest, the round face's cheeks the fullest, the long face's
    /// chin the furthest forward, the fine nose the smallest, the square
    /// brow the strongest.
    #[test]
    fn the_face_shapes_are_their_own_and_keep_to_classic_at_the_hair_and_the_straps() {
        use ocw_core::character::{FACES, list_id};
        assert_eq!(SHAPES, FACES.len());
        for (k, c) in CASTS.iter().enumerate() {
            assert_eq!(c.id, list_id(&FACES, k as u8));
            assert_eq!(Face::of(k).shape(), k);
        }
        assert_eq!(Face::of(99).shape(), 0, "past the list: Classic");
        let classic = Face::get();
        let (nx, ny) = classic.size();
        for (k, cast) in CASTS.iter().enumerate().skip(1) {
            let f = Face::of(k);
            assert_eq!(f.size(), (nx, ny));
            let mut most = 0.0f32;
            for j in 0..ny {
                for i in 0..nx {
                    let n = j * nx + i;
                    let d = f.r[n] - classic.r[n];
                    let (a, h) = (f.a[i], f.h[j]);
                    most = most.max(d.abs());
                    if keep(a, h) == 0.0 {
                        assert_eq!(d, 0.0, "{}: the hair's skin at ({i}, {j})", cast.id);
                    }
                    if under_straps(a, h) >= 1.0 {
                        assert!(d <= 1e-7, "{}: out at the straps ({i}, {j}): {d}", cast.id);
                    }
                    let twin = f.r[j * nx + nx - 1 - i];
                    // (The rim lies under the head as drawn, whose own
                    // triangles are not mirrored to the micrometre.)
                    let rim = i == 0 || j == 0 || i + 1 == nx || j + 1 == ny;
                    assert!(
                        rim || (twin - f.r[n]).abs() < 1e-5,
                        "{} mirrored at ({i}, {j}): {twin} {}",
                        cast.id,
                        f.r[n]
                    );
                }
            }
            assert!(most > 0.002, "{}: {most}", cast.id);
        }
        let x_at = |k: usize, deg: f32, h: f32| {
            Face::of(k).surface(deg.to_radians(), h).0.x - classic.skull.x
        };
        let z_at = |k: usize, x: f32, y: f32| Face::of(k).on(x, y).0.z - classic.skull.z;
        let (fine, square, round, long) = (1, 2, 3, 4);
        let jaw = |k| x_at(k, 52.0, -0.075);
        assert!(jaw(square) > jaw(0) + 0.002, "{} {}", jaw(square), jaw(0));
        assert!(jaw(fine) < jaw(0) - 0.0015, "{} {}", jaw(fine), jaw(0));
        let cheeks = |k| x_at(k, 48.0, -0.025);
        assert!(
            cheeks(round) > cheeks(0) + 0.0015,
            "{} {}",
            cheeks(round),
            cheeks(0)
        );
        assert!(
            cheeks(long) < cheeks(0) - 0.001,
            "{} {}",
            cheeks(long),
            cheeks(0)
        );
        let chin = |k: usize| Face::of(k).surface(0.0, -0.083).0.z - classic.skull.z;
        assert!(
            chin(long) < chin(0) - 0.001,
            "chin {} {}",
            chin(long),
            chin(0)
        );
        let nose = |k: usize| z_at(k, 0.0, Face::of(k).m.nose_base + 0.008);
        assert!(nose(fine) > nose(0) + 0.001, "{} {}", nose(fine), nose(0));
        let brow = |k| z_at(k, at::EYE[0], at::BROW_Y);
        assert!(
            brow(square) < brow(0) - 0.001,
            "{} {}",
            brow(square),
            brow(0)
        );
        // Oval and Heart (4S F3): the oval jaw between Fine's and
        // Classic's; the heart's cheekbones wider than Classic's over a
        // jaw narrower than it, to a narrow chin.
        let (oval, heart) = (5, 6);
        assert!(
            jaw(oval) < jaw(0) - 0.0005 && jaw(oval) > jaw(fine) + 0.0005,
            "oval jaw {} ({} … {})",
            jaw(oval),
            jaw(fine),
            jaw(0)
        );
        let high = |k| x_at(k, 50.0, -0.012);
        assert!(
            high(heart) > high(0) + 0.0005,
            "{} {}",
            high(heart),
            high(0)
        );
        assert!(jaw(heart) < jaw(0) - 0.001, "{} {}", jaw(heart), jaw(0));
        let chin_w = |k| x_at(k, 16.0, -0.086);
        assert!(
            chin_w(heart) < chin_w(0) - 0.0006,
            "{} {}",
            chin_w(heart),
            chin_w(0)
        );
    }

    /// The female-to-male slider (4S F3): every shape's female end has
    /// every part with the same triangles as its male end – the morph
    /// target of the face file, the beards and moustaches too (their
    /// cells chosen on the male end) –, keeps to the Classic face where
    /// the hair lies and never comes out of it under the straps; and it
    /// is what the slider says: the jaw and the chin narrower, the brow
    /// ridge further back, the cheekbones higher, fuller lips, a finer
    /// nose, larger eyes with eyelashes standing out, thinner arched
    /// brows. The male end is the face as drawn before (`set_of`).
    #[test]
    fn the_female_end_of_every_shape_has_the_same_triangles_and_is_softer() {
        let classic = Face::get();
        let (nx, ny) = classic.size();
        for (k, cast) in CASTS.iter().enumerate() {
            let id = cast.id;
            assert!(std::ptr::eq(set_of(k), set_of_end(k, false)));
            let (male, fem) = (set_of(k), target(k));
            let pairs = [
                (&male.face, &fem.face),
                (&male.lids[0], &fem.lids[0]),
                (&male.lids[1], &fem.lids[1]),
                (&male.lips.0, &fem.lips.0),
                (&male.lips.1, &fem.lips.1),
                (&male.lines[0], &fem.lines[0]),
                (&male.lines[1], &fem.lines[1]),
                (&male.soft_jaw, &fem.soft_jaw),
                (&male.liner, &fem.liner),
            ]
            .into_iter()
            .chain(male.beards.iter().zip(&fem.beards))
            .chain(male.moustaches.iter().zip(&fem.moustaches));
            for (a, b) in pairs {
                for (slot, s) in a.shapes() {
                    let t = shape(b, slot);
                    assert_eq!(s.indices, t.indices, "{id}: {slot}");
                    assert_eq!(s.positions.len(), t.positions.len(), "{id}: {slot}");
                }
            }
            let (m, f) = (Face::of(k), Face::of_end(k, true));
            assert!(f.is_female() && !m.is_female());
            for j in 0..ny {
                for i in 0..nx {
                    let n = j * nx + i;
                    let d = f.r[n] - classic.r[n];
                    let (a, h) = (f.a[i], f.h[j]);
                    if keep(a, h) == 0.0 {
                        assert_eq!(d, 0.0, "{id}: the hair's skin at ({i}, {j})");
                    }
                    if under_straps(a, h) >= 1.0 {
                        assert!(d <= 1e-7, "{id}: out at the straps ({i}, {j}): {d}");
                    }
                }
            }
            let x_at = |g: &Face, deg: f32, h: f32| g.surface(deg.to_radians(), h).0.x - g.skull.x;
            let z_at = |g: &Face, x: f32, y: f32| g.on(x, y).0.z - g.skull.z;
            let jaw = |g: &Face| x_at(g, 52.0, -0.075);
            assert!(jaw(f) < jaw(m) - 0.001, "{id}: jaw {} {}", jaw(f), jaw(m));
            let chin = |g: &Face| x_at(g, 16.0, -0.086);
            assert!(
                chin(f) < chin(m) - 0.0004,
                "{id}: chin {} {}",
                chin(f),
                chin(m)
            );
            let brow = |g: &Face| z_at(g, at::EYE[0], at::BROW_Y);
            assert!(
                brow(f) > brow(m) + 0.0004,
                "{id}: brow {} {}",
                brow(f),
                brow(m)
            );
            // The cheekbones: fuller high, against low on the cheek.
            let lift = |g: &Face| x_at(g, 46.0, -0.006) - x_at(g, 46.0, -0.034);
            assert!(
                lift(f) > lift(m) + 0.0001,
                "{id}: cheekbones {} {}",
                lift(f),
                lift(m)
            );
            let lips = |g: &Face| {
                let (top, _, bottom) = g.lip_lines(0.2);
                top - bottom
            };
            assert!(lips(f) > lips(m) * 1.12, "{id}: lips");
            let nose = |g: &Face| z_at(g, 0.0, g.m.nose_base + 0.008);
            assert!(
                nose(f) > nose(m) + 0.0006,
                "{id}: nose {} {}",
                nose(f),
                nose(m)
            );
            assert!(f.eye_half() > m.eye_half() * 1.03, "{id}: eyes wider");
            assert!(
                f.lid_edges(0.0).0 > m.lid_edges(0.0).0 * 1.05,
                "{id}: eyes higher"
            );
            assert!(f.m.brow_thick < 0.7 && f.m.brow_arch > 1.4, "{id}: brows");
            assert_eq!((m.m.lash, m.m.brow_thick, m.m.eye_wide), (0.0, 1.0, 1.0));
            // The eye slot also carries the nostrils, which follow the
            // changing depth of the nose. Measure just the lashes here.
            let (a, b) = (shape(&male.face, "eye"), shape(&fem.face, "eye"));
            let most = a
                .positions
                .iter()
                .zip(&b.positions)
                .filter(|(p, _)| p.y > m.skull.y + at::EYE[1] - at::LID_DOWN)
                .map(|(p, q)| p.distance(*q))
                .fold(0.0f32, f32::max);
            assert!((0.0015..0.004).contains(&most), "{id}: lashes {most}");
            // The brows' hair moved (thinner, arched).
            let (a, b) = (shape(&male.face, "hair"), shape(&fem.face, "hair"));
            let span = |s: &Shape| {
                let ys = s.positions.iter().map(|p| p.y);
                ys.clone().fold(f32::MIN, f32::max) - ys.fold(f32::MAX, f32::min)
            };
            assert!(span(a) != span(b), "{id}: brows");
        }
    }

    /// The eyeliner (4S F3): per eye a band over the lash line and a wing
    /// out of the outer corner, in front of the lids' skin and the lash
    /// line (never under the skin), its own node's parts; on both ends.
    #[test]
    fn the_eyeliner_lies_over_the_lash_line() {
        for k in 0..2 * SHAPES {
            let (f, set) = (face_end(k), set_end(k));
            let s = shape(&set.liner, "liner");
            assert_eq!(s.triangles(), 2 * 8, "{k}");
            for p in &s.positions {
                let q = *p - f.skull;
                assert!(
                    q.y > at::EYE[1] - 0.001 && q.y < at::EYE[1] + 0.012,
                    "{k}: {q}"
                );
                assert!(q.x.abs() > 0.008 && q.x.abs() < 0.058, "{k}: {q}");
                assert!(f.over(*p) > -0.0002, "{k}: under the skin at {q}");
            }
        }
    }

    /// Blinking (4N Q33 (b)): per eye a lid of its own, 36 triangles; built closed it covers the eye's whole opening in front
    /// of the white, the iris and the glint, and lies inside the lids'
    /// skin (it slides out from under the upper lid); turned up by
    /// [`LID_OPEN`] at rest it lies above the upper lid's edge – behind
    /// the lid's skin – and under the face's skin, so open eyes show
    /// nothing of it; never near the brows. On every face shape.
    #[test]
    fn the_moving_lid_stays_under_the_upper_fold() {
        for k in 0..SHAPES {
            let (a, b) = (set_of_end(k, false), set_of_end(k, true));
            let (first, last) = (Face::of_end(k, false), Face::of_end(k, true));
            for t in [0.0, 0.5, 1.0] {
                let skin: Vec<_> = shape(&a.face, "skin")
                    .tris()
                    .zip(shape(&b.face, "skin").tris())
                    .map(|(p, q)| [0, 1, 2].map(|i| p[i].lerp(q[i], t)))
                    .collect();
                for side in 0..2 {
                    let c = eye_centre(side);
                    let start = &shape(&a.lids[side], "skin").positions;
                    let end = &shape(&b.lids[side], "skin").positions;
                    for step in 1..20 {
                        let turn = rider::blink_lid_rotation(step as f32 / 20.0);
                        for (p, q) in start.iter().zip(end) {
                            let s = turn * (p.lerp(*q, t) - c);
                            // The old shell stuck out through the upper fold
                            // for a few frames even with the pupil uncovered.
                            let px = s.x * c.x.signum() - at::BALL_IN;
                            let edge =
                                |f: &Face| f.lid_edges((px / f.eye_half()).clamp(-1.0, 1.0)).0;
                            let top = (1.0 - t) * edge(first) + t * edge(last);
                            if s.y > top + 0.001 {
                                let point = c + s;
                                let o = Vec3::new(point.x, point.y, 0.0);
                                let gap = ray_last_hit(o, Vec3::NEG_Z, &skin).unwrap() + point.z;
                                assert!(gap > 0.00005, "face {k}, {side}, {t}, step {step}, {gap}");
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn half_a_blink_covers_the_top_of_the_iris() {
        let turn = rider::blink_lid_rotation(0.5);
        for k in 0..2 * SHAPES {
            for (side, lid) in set_end(k).lids.iter().enumerate() {
                let c = eye_centre(side);
                let tris: Vec<_> = shape(lid, "skin")
                    .tris()
                    .map(|tri| tri.map(|p| turn * (p - c)))
                    .collect();
                let x = c.x.signum() * at::BALL_IN;
                let covers = |y| ray_last_hit(Vec3::new(x, y, 0.0), Vec3::NEG_Z, &tris).is_some();
                assert!(covers(0.002) && !covers(-0.002), "face {k}, {side}");
            }
        }
    }

    #[test]
    fn the_blink_lids_close_over_the_eyes_and_hide_in_the_head_at_rest() {
        let rest = Quat::from_rotation_x(LID_OPEN);
        for k in 0..2 * SHAPES {
            let f = face_end(k);
            let set = set_end(k);
            for (side, lid) in set.lids.iter().enumerate() {
                let s = shape(lid, "skin");
                assert!((30..=40).contains(&s.triangles()), "{}", s.triangles());
                let c = eye_centre(side);
                let sd = if side == 0 { -1.0 } else { 1.0 };
                assert_eq!(eye_centres(f.skull)[side].1, sd);
                let tris: Vec<[Vec3; 3]> = s.tris().collect();
                // Closed: in front of the eye at every point of the
                // opening.
                for m in 0..=10 {
                    let t = -0.95 + 1.9 * m as f32 / 10.0;
                    let (up, down) = f.lid_edges(t);
                    // (Up to just under the upper lid's edge, which covers
                    // the rest.)
                    for v in [0.02, 0.5, 0.9] {
                        let y = down + (up - down) * v;
                        let eye = ball(c, sd, t * at::EYE_HALF_WIDTH, y, at::BALL + 0.0006);
                        let front = tris.iter().find_map(|t| {
                            let (a, b, cc) = (t[0], t[1], t[2]);
                            let d = |p: Vec3, q: Vec3| {
                                (q.x - p.x) * (eye.y - p.y) - (q.y - p.y) * (eye.x - p.x)
                            };
                            let (u, v2, w) = (d(a, b), d(b, cc), d(cc, a));
                            let inside = (u >= 0.0 && v2 >= 0.0 && w >= 0.0)
                                || (u <= 0.0 && v2 <= 0.0 && w <= 0.0);
                            // The lid's depth there (barycentric).
                            let area = u + v2 + w;
                            inside.then(|| (a.z * v2 + b.z * w + cc.z * u) / area)
                        });
                        let z = front.unwrap_or_else(|| panic!("{k} {side}: open at {t}, {v}"));
                        assert!(
                            z < eye.z,
                            "{k} {side}: behind the eye at {t}, {v}: {z} vs {}",
                            eye.z
                        );
                    }
                }
                for p in &s.positions {
                    let r = (*p - c).length();
                    assert!((r - BLINK_R).abs() < 1e-4, "on its sphere: {r}");
                    assert!(r < at::BALL + at::LID, "inside the lids' skin");
                    assert!(
                        p.y - c.y < at::LID_UP * f.m.eye_high + LID_TUCK + 0.001,
                        "not at the brows"
                    );
                }
                // At rest: above the upper lid's edge – behind the upper
                // lid's skin, which runs from its edge over the eye's
                // sphere and out into the face up to `far` (`eyes`) – and
                // beyond it under the face's skin.
                for p in &s.positions {
                    let q = c + rest * (*p - c);
                    // Even inside the arc of the lid, an exposed
                    // corner shows as a pale triangle above the iris.
                    assert!(
                        f.over(q) < -0.0003,
                        "{k} {side}: blink lid at {q}, depth {}",
                        f.over(q)
                    );
                    let local = q - c;
                    let t = ((sd * local.x - at::BALL_IN) / f.eye_half()).clamp(-1.0, 1.0);
                    let up = f.lid_edges(t).0;
                    assert!(
                        local.y > up + 0.0004,
                        "{k} {side}: under the lid's edge at {local}"
                    );
                    assert!(local.length() < at::BALL + at::LID, "behind the lid");
                    let far = 0.0125 * (1.0 - (0.72 * t).powi(2)).sqrt();
                    if local.y > far + 0.0005 {
                        let over = f.over(q);
                        assert!(over < 0.0, "{k} {side}: {over} out of the skin at {local}");
                    }
                }
            }
        }
    }

    /// Every part survives Blender (spec 15P): each triangle has an area
    /// and its vertex normals on its front; vertex colours, where a part
    /// has them, are never over 1.
    #[test]
    fn every_part_has_sound_triangles() {
        for k in 0..2 * SHAPES {
            sound_triangles(k);
        }
    }

    fn sound_triangles(k: usize) {
        let face_k = k;
        let set = set_end(k);
        let parts = [
            &set.face,
            &set.lids[0],
            &set.lids[1],
            &set.lips.0,
            &set.lips.1,
            &set.lines[0],
            &set.lines[1],
            &set.soft_jaw,
            &set.liner,
        ]
        .into_iter()
        .chain(&set.beards)
        .chain(&set.moustaches);
        for part in parts {
            for (slot, s) in part.shapes() {
                assert!(s.triangles() > 0, "{slot}");
                for t in s.indices.chunks(3) {
                    let [a, b, c] = [0, 1, 2].map(|k| s.positions[t[k] as usize]);
                    let n = (b - a).cross(c - a);
                    assert!(n.length() > 1e-10, "{slot}: a triangle without an area");
                    for k in t {
                        let v = s.normals[*k as usize];
                        assert!((v.length() - 1.0).abs() < 1e-3);
                        let at = s.positions[*k as usize] - Face::get().skull;
                        assert!(
                            v.dot(n) > 0.0,
                            "face {face_k}, {slot}: a normal behind its triangle at {at}"
                        );
                    }
                }
                assert!(s.colors.len() <= s.positions.len());
                assert!(
                    s.colors.iter().flatten().all(|v| (0.0..=1.0).contains(v)),
                    "{slot}"
                );
            }
        }
    }
}
