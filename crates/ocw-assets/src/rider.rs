//! The generated low-poly rider (spec §2.6, §8.3): rigid body parts on a
//! node hierarchy (pelvis → thighs → shins → feet; pelvis → torso → head,
//! upper arms → forearms → hands), in the rest pose (standing, arms
//! hanging, facing −Z). Paint slots: jersey, accent (kit pattern), shorts,
//! skin, sock, sock_aero, shoe, shoe_race, overshoe, glove, glove_pad,
//! helmet, helmet_detail, lens, metal, hair.
//!
//! The kit's variants (spec §14 Phase 4, 4C, W4: helmets, cap, sleeves,
//! skinsuit, tights, socks, shoes, overshoes, gloves) and the character's
//! hair styles, faces and glasses are optional nodes ([`opt`],
//! [`VARIANTS`]); [`visible`] picks the ones a look shows. All generated
//! here: own work, MIT OR Apache-2.0 (licence rule 8A).

use glam::{Quat, Vec3};

use crate::mesh::{Cap, Parts, Ring, Shape, ray_last_hit};
use crate::model::{Model, Node};
use crate::pose::nodes::*;

/// Mesh resolution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Detail {
    /// Close up (LOD 0).
    High,
    /// Far away (LOD 1, merged into the bike's `lod1` node).
    Low,
}

impl Detail {
    /// Sides of a limb.
    pub fn sides(self) -> u32 {
        match self {
            Detail::High => 8,
            Detail::Low => 4,
        }
    }
}

/// Body measures (m) of the generated rider: about 1.78 m tall.
pub mod body {
    pub const HIP_HALF_WIDTH: f32 = 0.09;
    pub const THIGH: f32 = 0.43;
    pub const SHIN: f32 = 0.43;
    /// Ankle → cleat (under the ball of the foot, on the sole).
    pub const CLEAT: [f32; 3] = [0.0, -0.085, -0.1];
    /// Pelvis → lower back pivot.
    pub const TORSO_PIVOT: [f32; 3] = [0.0, 0.04, 0.03];
    /// Lower back → base of the neck.
    pub const TORSO: f32 = 0.5;
    pub const SHOULDER_HALF_WIDTH: f32 = 0.18;
    pub const SHOULDER_HEIGHT: f32 = 0.45;
    pub const UPPER_ARM: f32 = 0.29;
    pub const FOREARM: f32 = 0.26;
    /// Wrist → middle of the grip.
    pub const HAND: f32 = 0.07;
}

fn v(a: [f32; 3]) -> Vec3 {
    Vec3::from(a)
}

/// The optional nodes of the rider model (spec §14 Phase 4, 4C, W4): the
/// kit's variants, the base items they replace, and the character's hair,
/// faces and glasses. One choice per group is shown ([`visible`]).
pub mod opt {
    pub const HELMET_LIGHT: &str = "helmet_light";
    pub const HELMET_AERO_ROAD: &str = "helmet_aero_road";
    /// The red fedora (spec 4C *Free kit items*): a felt hat in the helmet
    /// slot.
    pub const HELMET_RED_FEDORA: &str = "helmet_red_fedora";
    /// The Christmas hat with the "newk it" logo (spec 4C *Free kit
    /// items*).
    pub const HELMET_CHRISTMAS_HAT: &str = "helmet_christmas_hat";
    pub const SLEEVE_UPPER: [&str; 2] = ["sleeve_upper_l", "sleeve_upper_r"];
    pub const SLEEVE_LONG: [&str; 2] = ["sleeve_long_l", "sleeve_long_r"];
    pub const SUIT_PELVIS: &str = "suit_pelvis";
    pub const SUIT_THIGH: [&str; 2] = ["suit_thigh_l", "suit_thigh_r"];
    pub const SHORTS_LONG: [&str; 2] = ["shorts_long_l", "shorts_long_r"];
    pub const TIGHTS_THIGH: [&str; 2] = ["tights_thigh_l", "tights_thigh_r"];
    pub const TIGHTS_SHIN: [&str; 2] = ["tights_shin_l", "tights_shin_r"];
    pub const SOCK_TALL: [&str; 2] = ["sock_tall_l", "sock_tall_r"];
    pub const SOCK_AERO: [&str; 2] = ["sock_aero_l", "sock_aero_r"];
    pub const SHOE_ROAD: [&str; 2] = ["shoe_road_l", "shoe_road_r"];
    pub const SHOE_RACE: [&str; 2] = ["shoe_race_l", "shoe_race_r"];
    pub const OVERSHOE: [&str; 2] = ["overshoe_l", "overshoe_r"];
    pub const GLOVE_MITT: [&str; 2] = ["glove_mitt_l", "glove_mitt_r"];
    pub const GLOVE_GEL: [&str; 2] = ["glove_gel_l", "glove_gel_r"];
    pub const GLOVE_FULL: [&str; 2] = ["glove_full_l", "glove_full_r"];
    pub const GLOVE_WINTER: [&str; 2] = ["glove_winter_l", "glove_winter_r"];
    /// The gloves' cuffs on the forearms (2026-11-28, the user: "whats
    /// the black cloth at the end of the arm? that does not look right"):
    /// a thin shell over the wrist that moves with the forearm, so it
    /// hugs the arm whatever the wrist does (the glove nodes above are on
    /// the hands).
    pub const GLOVE_MITT_CUFF: [&str; 2] = ["glove_mitt_cuff_l", "glove_mitt_cuff_r"];
    pub const GLOVE_GEL_CUFF: [&str; 2] = ["glove_gel_cuff_l", "glove_gel_cuff_r"];
    pub const GLOVE_FULL_CUFF: [&str; 2] = ["glove_full_cuff_l", "glove_full_cuff_r"];
    pub const GLOVE_WINTER_CUFF: [&str; 2] = ["glove_winter_cuff_l", "glove_winter_cuff_r"];
    /// The base mitts: hands and cuffs.
    pub const GLOVE_MITT_ALL: [&str; 4] = [
        GLOVE_MITT[0],
        GLOVE_MITT[1],
        GLOVE_MITT_CUFF[0],
        GLOVE_MITT_CUFF[1],
    ];
    pub const HAIR_CAP: &str = "hair_cap";
    pub const HAIR_BUZZ: &str = "hair_buzz";
    pub const HAIR_LONG: &str = "hair_long";
    pub const HAIR_TAIL: &str = "hair_tail";
    pub const HAIR_BUN: &str = "hair_bun";
    // The hair catalogue of spec §14 Phase 4, 4N N5 – since 4N *Hair*
    // one piece per style (`crate::hair`): every piece lies under every
    // helmet; tails, braids and buns leave below its rim at the back
    // (`crate::hair` and `crate::helmet` check it).
    pub const HAIR_SHAVED: &str = "hair_shaved";
    pub const HAIR_CREW_CUT: &str = "hair_crew_cut";
    pub const HAIR_PIXIE: &str = "hair_pixie";
    pub const HAIR_TEXTURED: &str = "hair_textured";
    pub const HAIR_SIDE_PART: &str = "hair_side_part";
    pub const HAIR_CURLS: &str = "hair_curls";
    pub const HAIR_AFRO: &str = "hair_afro";
    pub const HAIR_MID: &str = "hair_mid";
    pub const HAIR_LONG_CURLY: &str = "hair_long_curly";
    pub const HAIR_TAIL_LOW: &str = "hair_tail_low";
    pub const HAIR_BRAID: &str = "hair_braid";
    pub const HAIR_BRAIDS: &str = "hair_braids";
    pub const HAIR_BUN_LOW: &str = "hair_bun_low";
    pub const HAIR_LOCS: &str = "hair_locs";
    pub const HAIR_ROWS: &str = "hair_cornrows";
    // The women's styles of 4S F4.
    pub const HAIR_FRENCH_BRAID: &str = "hair_french_braid";
    pub const HAIR_BOXER_BRAIDS: &str = "hair_boxer_braids";
    pub const HAIR_BUN_MESSY: &str = "hair_bun_messy";
    pub const HAIR_BUN_BRAIDED: &str = "hair_bun_braided";
    pub const HAIR_HALF_UP: &str = "hair_half_up";
    pub const HAIR_BOB: &str = "hair_bob";
    pub const HAIR_BOB_LONG: &str = "hair_bob_long";
    pub const HAIR_LONG_WAVY: &str = "hair_long_wavy";
    /// The fringe (4S F4): an extra on any style, its own piece.
    pub const HAIR_FRINGE: &str = "hair_fringe";
    pub const HAIR_FRINGE_BARE: &str = "hair_fringe_bare";
    /// The moustaches of `ocw_core::character::MOUSTACHES` after "None"
    /// (4N N6; paint slot `facial_hair`).
    pub const MOUSTACHE: [&str; 5] = [
        "moustache_classic",
        "moustache_chevron",
        "moustache_handlebar",
        "moustache_horseshoe",
        "moustache_pencil",
    ];
    /// The beards of `ocw_core::character::BEARDS` after "None".
    pub const BEARD: [&str; 7] = [
        "beard_stubble",
        "beard_short_stubble",
        "beard_short_boxed",
        "beard_full",
        "beard_goatee",
        "beard_chin_strap",
        "beard_long",
    ];
    /// The base bodies' shoulders (in `ocw_core::BaseBody::ALL`'s order:
    /// A, B, B-athletic, B-curvy, C; 4N N2, 4S F2; the chests are the
    /// torso's own shape since 2026-12-13).
    pub const SHOULDERS: [&str; 5] = [
        "shoulders_a",
        "shoulders_b",
        "shoulders_b_athletic",
        "shoulders_b_curvy",
        "shoulders_c",
    ];
    /// The face's lines with the age (light, deeper) and the softer jaw
    /// (4N N3, Q12; paint slots `skin_line`, `skin`).
    pub const FACE_LINES: [&str; 2] = ["face_lines_light", "face_lines_deep"];
    pub const FACE_JAW: &str = "face_jaw_soft";
    pub const GLASSES_SPORT: &str = "glasses_sport";
    pub const GLASSES_ROUND: &str = "glasses_round";
    /// The cycling glasses (4C *Cycling glasses*, `ocw_core::glasses::PAIRS`
    /// in order, built by `crate::glasses`): the kit slot `glasses`.
    pub const GLASSES_PAIRS: [&str; 7] = {
        let mut out = [""; 7];
        let mut i = 0;
        while i < 7 {
            out[i] = ocw_core::glasses::PAIRS[i].node;
            i += 1;
        }
        out
    };
    /// The race number's paper plates on the hips (spec §14 Phase 8 T6),
    /// on the pelvis: shown when the look has a race number.
    pub const HIP_NUMBER: [&str; 2] = ["hip_number_l", "hip_number_r"];
}

/// The rider's hands (asked by the user 2026-11-17: "give the rider real
/// hands"; spec §14 Phase 4, 4N, Q25): a palm, a thumb and four fingers
/// with their knuckle segments, in one shape per grip ([`HandShape`]) –
/// nodes `hand_<shape>_<l|r>` under the hand, one shown at a time (the
/// pose picks it, [`crate::pose::Pose::hand_shapes`]). Each lies in the
/// hand's frame: the wrist at the origin, the fingers towards −y, the
/// knuckles along z (the index finger in front, −z), the palm's inner face
/// towards the body's middle (+x on the left hand, −x on the right). A
/// grip's bar runs along z through [`bar_centre`], the fingers wrap it at
/// its radius plus a finger's. Paint: the palm and the first finger
/// joints `glove` (every glove covers them), the middle and outer joints
/// `fingertip` (the skin out of fingerless mitts, the glove under full
/// and winter gloves). The far rider keeps the mitten (the low model's
/// glove ellipsoid).
pub mod hand {
    use crate::stable::Stable;
    use glam::Vec3;

    /// A hand's shape.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum HandShape {
        /// Round a bar: tops, drops, the TT extensions and base bar, the
        /// MTB grips.
        Wrap,
        /// Draped over a road lever's hood (Phase 4 Q31 (a)): the palm on
        /// top, the fingers over its front.
        Hoods,
        /// The handshake grip on a road lever's hood (Phase 4 Q31 (b)):
        /// the palm against the hood's outer side, the fingers wrapped
        /// round its nose and the lever under it, the thumb over the top
        /// on the inside.
        Handshake,
        /// Holding the phone of the status signs.
        Phone,
        /// Loose, a little curled: standing, the hand off the bar.
        Relaxed,
        /// Open, the fingers straight: arms up at the finish.
        Open,
    }

    impl HandShape {
        pub const ALL: [HandShape; 6] = [
            HandShape::Wrap,
            HandShape::Hoods,
            HandShape::Handshake,
            HandShape::Phone,
            HandShape::Relaxed,
            HandShape::Open,
        ];

        pub fn id(self) -> &'static str {
            match self {
                HandShape::Wrap => "wrap",
                HandShape::Hoods => "hoods",
                HandShape::Handshake => "handshake",
                HandShape::Phone => "phone",
                HandShape::Relaxed => "relaxed",
                HandShape::Open => "open",
            }
        }

        /// The radius the fingers wrap (model metres, at the default
        /// height; a short rider's hand is smaller, so it is generous):
        /// `None` for the free shapes.
        pub fn wrap_radius(self) -> Option<f32> {
            match self {
                HandShape::Wrap => Some(WRAP_RADIUS),
                HandShape::Hoods => Some(HOODS_RADIUS),
                HandShape::Handshake => Some(HANDSHAKE_RADIUS),
                HandShape::Phone => Some(PHONE_RADIUS),
                HandShape::Relaxed | HandShape::Open => None,
            }
        }
    }

    /// Bar radii the shapes wrap (model metres): bars and grips up to
    /// 1.65 cm (with tape) for a rider 0.84 times the default height; a
    /// hood's body; the phone's edge.
    pub const WRAP_RADIUS: f32 = 0.0205;
    pub const HOODS_RADIUS: f32 = 0.042;
    pub const PHONE_RADIUS: f32 = 0.03;
    /// The handshake grip's "bar": an upright post through the hood's
    /// nose (and the lever under it) the fingers wrap (model metres; the
    /// hood is 3.2 cm wide, so a short rider's hand still clears it).
    pub const HANDSHAKE_RADIUS: f32 = 0.024;
    /// The handshake thumb's joints (u towards the post, v, z; the hand's
    /// frame, index side −z up): from the palm's top edge over the hood's
    /// top to its inner side, forward.
    pub const HANDSHAKE_THUMB: [[f32; 3]; 3] = [
        [0.024, -0.038, -0.037],
        [0.042, -0.05, -0.037],
        [0.056, -0.058, -0.026],
    ];
    /// On the hoods, how much each finger (index first) bends further at
    /// its middle and outer joint (rad) after its base joint has followed
    /// the hood's arc (2026-11-28, from riders' hands on the hoods: the
    /// index finger reaches over the hood's front towards the lever, the
    /// others curl round under the hood, the little finger most; before,
    /// all four ran on straight down in front of the lever). Second pass
    /// (v2): the index finger and the little finger curl further; the
    /// middle and ring fingers lie over the hood's nose and curl as far as
    /// it leaves room (`pose::hand_tests::sweep_the_hoods_curl`).
    pub const HOODS_CURL: [[f32; 2]; 4] = [[0.5, 0.3], [0.4, 0.24], [0.28, 0.2], [0.6, 0.36]];
    /// A finger's radius at its base and at its tip.
    pub const FINGER_RADIUS: f32 = 0.0085;
    pub const TIP_RADIUS: f32 = 0.0068;
    /// The palm: its half thickness (x), half length (y), half width (z),
    /// its centre's y, and the knuckles' y.
    pub const PALM_HALF: [f32; 3] = [0.012, 0.041, 0.037];
    pub const PALM_Y: f32 = -0.046;
    pub const KNUCKLE_Y: f32 = -0.085;
    /// Where a grip's bar crosses the hand's long axis (y).
    pub const BAR_Y: f32 = -0.07;
    /// The wrap's oblique grip (2026-11-28, from riders' hands in the
    /// drops: "how riders grab the handlebar"): the bar runs across the
    /// palm at this angle (rad) from straight across, from the base of
    /// the index finger to the heel of the hand at the little finger's
    /// side, as a hand holds a bar in a power grip – the fingers each
    /// curl round it a little further towards the little finger. So the
    /// hand lies more along the forearm round a bar that runs forward
    /// (the drops, the TT bars) and the wrist stays nearly straight.
    pub const WRAP_OBLIQUE: f32 = 0.55;
    /// The wrap thumb's joints' angles round the bar (rad, in the hand's
    /// (x, y) plane about the bar's centre: 0 = the side away from the
    /// palm, π/2 = towards the wrist): from the palm's edge over the
    /// wrist's side round to the far side, against the fingers (a power
    /// grip), over the index finger.
    pub const WRAP_THUMB_PHI: [f32; 3] = [2.2, 1.3, 0.5];
    /// The thumb over a hood past its base (x towards the palm's side,
    /// y, z): down the hood's inner side and forward.
    pub const HOOD_THUMB: [[f32; 3]; 3] = [
        [0.02, -0.045, -0.04],
        [0.034, -0.06, -0.038],
        [0.044, -0.075, -0.034],
    ];
    /// The relaxed hand's bend at the index finger's base, middle and
    /// outer joint (rad; each finger towards the little one a little more).
    pub const RELAXED_BEND: [f32; 3] = [0.25, 0.45, 0.25];
    /// The fingers: knuckle z (index in front), joint lengths (base,
    /// middle, outer).
    pub const FINGERS: [(f32, [f32; 3]); 4] = [
        (-0.027, [0.040, 0.025, 0.020]),
        (-0.009, [0.044, 0.028, 0.021]),
        (0.009, [0.041, 0.026, 0.020]),
        (0.026, [0.032, 0.020, 0.018]),
    ];

    /// The node of `shape` on hand `side` (0 left, 1 right).
    pub fn node(shape: HandShape, side: usize) -> &'static str {
        const NAMES: [[&str; 2]; 6] = [
            ["hand_wrap_l", "hand_wrap_r"],
            ["hand_hoods_l", "hand_hoods_r"],
            ["hand_handshake_l", "hand_handshake_r"],
            ["hand_phone_l", "hand_phone_r"],
            ["hand_relaxed_l", "hand_relaxed_r"],
            ["hand_open_l", "hand_open_r"],
        ];
        let i = HandShape::ALL.iter().position(|s| *s == shape).unwrap_or(0);
        NAMES[i][side.min(1)]
    }

    /// The shape and side of a hand node.
    pub fn of_node(name: &str) -> Option<(HandShape, usize)> {
        HandShape::ALL.into_iter().find_map(|s| {
            (0..2)
                .find(|side| node(s, *side) == name)
                .map(|side| (s, side))
        })
    }

    /// Every hand shape node.
    pub fn nodes() -> Vec<&'static str> {
        HandShape::ALL
            .into_iter()
            .flat_map(|s| [node(s, 0), node(s, 1)])
            .collect()
    }

    /// The hand nodes not shown while both hands are `shape`.
    pub fn others(shape: HandShape) -> Vec<&'static str> {
        HandShape::ALL
            .into_iter()
            .filter(|s| *s != shape)
            .flat_map(|s| [node(s, 0), node(s, 1)])
            .collect()
    }

    /// Whether a worn kit's gloves cover the fingertips (full and winter
    /// gloves; the base mitts and gel gloves are fingerless). `kit`: the
    /// rider variant ids of the worn items.
    pub fn covers_fingertips(kit: &[String]) -> bool {
        kit.iter()
            .any(|k| k == "gloves-full" || k == "gloves-winter")
    }

    /// +1 on the left hand (the palm faces +x), −1 on the right.
    pub fn palm_sign(side: usize) -> f32 {
        if side == 0 { 1.0 } else { -1.0 }
    }

    /// The centre of the bar `shape` wraps, in the hand's frame (on its
    /// axis, [`bar_axis`], where it crosses the hand's long axis): beside
    /// the palm's inner face, level with the base of the fingers.
    pub fn bar_centre(shape: HandShape, side: usize) -> Option<Vec3> {
        let r = shape.wrap_radius()?;
        Some(Vec3::new(palm_sign(side) * (PALM_HALF[0] + r), BAR_Y, 0.0))
    }

    /// How far the bar `shape` wraps runs obliquely across the palm (rad,
    /// [`WRAP_OBLIQUE`] for the wrap; the others straight across).
    pub fn oblique(shape: HandShape) -> f32 {
        if shape == HandShape::Wrap {
            WRAP_OBLIQUE
        } else {
            0.0
        }
    }

    /// The axis of the bar `shape` wraps in the hand's frame (both hands
    /// alike): along z (the knuckle line), tilted by [`oblique`] towards
    /// the wrist (+y) on the little finger's side (+z).
    pub fn bar_axis(shape: HandShape) -> Vec3 {
        let (s, c) = oblique(shape).sin_cos();
        Vec3::new(0.0, s, c)
    }

    /// The bar's centre (u towards the bar, y) in the plane of the digit
    /// at knuckle `z`, and the radius of its section there (the bar runs
    /// obliquely, so the section is an ellipse; the circle round its long
    /// side holds it).
    fn bar_in_plane(shape: HandShape, z: f32, r: f32) -> (f32, f32, f32) {
        let o = oblique(shape);
        (PALM_HALF[0] + r, BAR_Y + z * o.tan_st(), r / o.cos())
    }

    /// The palm's ends (y): the heel's rounded end at the wrist and the
    /// knuckle end, hidden in the fingers' bases.
    pub const PALM_HEEL_Y: f32 = -0.003;
    pub const PALM_END_Y: f32 = -0.09;
    /// Rings along the palm and points per ring.
    const PALM_RINGS: usize = 7;
    const PALM_SIDES: usize = 12;

    /// A smooth bump: 1 at `c`, falling to 0 at `half` away (cos²).
    fn bump(x: f32, c: f32, half: f32) -> f32 {
        let d = ((x - c) / half).abs();
        if d >= 1.0 {
            0.0
        } else {
            (d * std::f32::consts::FRAC_PI_2).cos().powi(2)
        }
    }

    /// The palm of hand `side` in the hand's frame (bug 2026-11-17: "the
    /// palm is a plain box"): a rounded slab, narrower at the wrist than
    /// at the knuckles, its heel rounded, the thumb's ball (thenar) and
    /// the little finger's edge (hypothenar) raised on the inner face
    /// above where a bar lies, a ridge of knuckles on the back over each
    /// finger's base. Its inner face stays at [`PALM_HALF`]`[0]` where the
    /// grips' bars lie ([`bar_centre`]). Vertices and outward triangles
    /// (smooth normals).
    pub fn palm(side: usize) -> (Vec<Vec3>, Vec<[u32; 3]>) {
        use std::f32::consts::TAU;
        let n = palm_sign(side);
        // Along the palm (0 = heel, 1 = knuckles) and the end rounding.
        // Spend a single span on the heel tucked inside the cuff.
        // Keep the tighter spacing where the fingers join the palm.
        const T: [f32; PALM_RINGS] = [0.0, 0.17, 0.42, 0.62, 0.8, 0.92, 1.0];
        const ROUND: [f32; PALM_RINGS] = [0.55, 0.95, 1.0, 1.0, 0.99, 0.9, 0.62];
        let mut verts = Vec::with_capacity(PALM_RINGS * PALM_SIDES + 2);
        for (t, round) in T.iter().zip(ROUND) {
            let y = PALM_HEEL_Y + (PALM_END_Y - PALM_HEEL_Y) * t;
            // Tapered: the wrist narrower than the knuckle line, thinner
            // towards the knuckles.
            let widen = (t / 0.7).min(1.0);
            let hz = (0.029 + (PALM_HALF[2] - 0.029) * widen * (2.0 - widen)) * round;
            let hx = (0.0128 - 0.0015 * t) * round.sqrt();
            for k in 0..PALM_SIDES {
                let a = (k as f32 + 0.5) / PALM_SIDES as f32 * TAU;
                let (s, c) = a.sin_cos();
                // A rounded box's section (superellipse).
                let shape = |v: f32| v.signum() * v.abs().powf(0.55);
                let mut u = hx * shape(c);
                let z = hz * shape(s);
                if c > 0.0 {
                    // The inner face: the thumb's ball (index side, −z)
                    // and the little finger's edge, above the bars.
                    let thenar = 0.0065 * bump(y, -0.03, 0.026) * bump(z, -0.021, 0.022);
                    let hypo = 0.0035 * bump(y, -0.034, 0.02) * bump(z, 0.022, 0.018);
                    u += (thenar + hypo) * c.powf(0.5);
                } else {
                    // The back: the knuckles over the fingers' bases.
                    let ridge: f32 = FINGERS.iter().map(|(fz, _)| bump(z, *fz, 0.0085)).sum();
                    u -= 0.003
                        * (0.5 + 0.5 * ridge.min(1.0))
                        * bump(y, KNUCKLE_Y + 0.001, 0.011)
                        * (-c).powf(0.5);
                }
                verts.push(Vec3::new(n * u, y, z));
            }
        }
        let heel = verts.len() as u32;
        verts.push(Vec3::new(0.0, PALM_HEEL_Y + 0.004, 0.0));
        let tip = heel + 1;
        verts.push(Vec3::new(0.0, PALM_END_Y - 0.0035, 0.0));
        let at = |i: usize, k: usize| (i * PALM_SIDES + k % PALM_SIDES) as u32;
        let mut tris = Vec::with_capacity(2 * PALM_SIDES * PALM_RINGS);
        for i in 0..PALM_RINGS - 1 {
            for k in 0..PALM_SIDES {
                tris.push([at(i, k), at(i, k + 1), at(i + 1, k)]);
                tris.push([at(i, k + 1), at(i + 1, k + 1), at(i + 1, k)]);
            }
        }
        for k in 0..PALM_SIDES {
            tris.push([heel, at(0, k + 1), at(0, k)]);
            tris.push([tip, at(PALM_RINGS - 1, k), at(PALM_RINGS - 1, k + 1)]);
        }
        // Outward: away from the palm's centre line.
        for t in &mut tris {
            let [a, b, c] = t.map(|i| verts[i as usize]);
            let centre = (a + b + c) / 3.0;
            let axis = Vec3::new(0.0, centre.y.clamp(PALM_END_Y, PALM_HEEL_Y), 0.0);
            if (b - a).cross(c - a).dot(centre - axis) < 0.0 {
                t.swap(1, 2);
            }
        }
        (verts, tris)
    }

    /// A finger's or the thumb's centre line in the hand's frame, from its
    /// knuckle to its tip, with the index (in the line's points) where the
    /// base joint ends (the glove's edge of a fingerless mitt).
    #[derive(Debug, Clone, PartialEq)]
    pub struct Digit {
        pub points: Vec<Vec3>,
        pub base_end: usize,
    }

    /// Points per joint along a finger's line.
    const PER_JOINT: [usize; 3] = [3, 2, 2];

    /// A line `len` long through the 2D path `at(t)` (t in 0 … `len`),
    /// sampled per joint; `z` across.
    fn sampled(lens: [f32; 3], z: f32, at: impl Fn(f32) -> (f32, f32), n: f32) -> Digit {
        let mut points = Vec::new();
        let mut s = 0.0;
        let mut base_end = 0;
        let (u, v) = at(0.0);
        points.push(Vec3::new(n * u, v, z));
        for (j, len) in lens.iter().enumerate() {
            for k in 1..=PER_JOINT[j] {
                let (u, v) = at(s + len * k as f32 / PER_JOINT[j] as f32);
                points.push(Vec3::new(n * u, v, z));
            }
            s += len;
            if j == 0 {
                base_end = points.len() - 1;
            }
        }
        Digit { points, base_end }
    }

    /// The four fingers of `shape` on hand `side` (index first).
    pub fn fingers(shape: HandShape, side: usize) -> Vec<Digit> {
        fingers_curled(shape, side, HOODS_CURL)
    }

    /// [`fingers`] with the hoods' curl `curl` ([`HOODS_CURL`]).
    pub fn fingers_curled(shape: HandShape, side: usize, curl: [[f32; 2]; 4]) -> Vec<Digit> {
        let n = palm_sign(side);
        // In the hand's frame across the palm: u towards the bar (n·x), v
        // = y.
        let knuckle = (PALM_HALF[0] * 0.35, KNUCKLE_Y + 0.002);
        FINGERS
            .iter()
            .enumerate()
            .map(|(i, (z, lens))| {
                let spread = (i as f32 - 1.5) * 0.004;
                match shape.wrap_radius() {
                    Some(r) => {
                        // Round the bar at its radius plus a finger's
                        // (where the oblique bar crosses this finger).
                        let (bu, bv, rs) = bar_in_plane(shape, *z, r);
                        let rf = rs + FINGER_RADIUS + 0.0008;
                        // From the knuckle straight to where the finger
                        // meets the bar (a knuckle further from the bar
                        // than the finger wraps it), then round it.
                        let (ku, kv) = (knuckle.0 - bu, knuckle.1 - bv);
                        let kd = (ku * ku + kv * kv).sqrt();
                        let reach = (kd * kd - rf * rf).max(0.0).sqrt();
                        let phi0 = kv.atan2_st(ku) + (rf / kd.max(rf)).min(1.0).acos_st();
                        let k0 = (bu + rf * phi0.cos(), bv + rf * phi0.sin());
                        // Over a hood's (or a bar end's) front and the
                        // phone's edge only partly: then straight on.
                        // On the hoods (2026-11-28, from riders' hands on
                        // the hoods: "how riders grab the handlebar"): the
                        // index finger over the hood's front towards the
                        // lever, the others curled further round under
                        // it, the little finger most – not four straight
                        // fingers hanging down in front of the lever.
                        let limit = match shape {
                            HandShape::Hoods => 1.35,
                            HandShape::Phone => 1.6,
                            _ => f32::MAX,
                        };
                        // On the hoods the middle and outer joints bend
                        // on beyond the arc (HOODS_CURL); elsewhere none.
                        let kinks = if shape == HandShape::Hoods {
                            curl[i]
                        } else {
                            [0.0, 0.0]
                        };
                        // The base joint's share round the bar.
                        let l0 = (lens[0] - reach).max(0.0);
                        sampled(
                            *lens,
                            *z,
                            |t| {
                                if t < reach {
                                    let f = t / reach;
                                    return (
                                        knuckle.0 + (k0.0 - knuckle.0) * f,
                                        knuckle.1 + (k0.1 - knuckle.1) * f,
                                    );
                                }
                                let t = t - reach;
                                let base = if kinks == [0.0, 0.0] { t } else { t.min(l0) };
                                let a = (base / rf).min(limit);
                                let mut dir = phi0 + a;
                                let rest = base - a * rf;
                                let mut u = bu + rf * dir.cos() - rest * dir.sin();
                                let mut v = bv + rf * dir.sin() + rest * dir.cos();
                                let mut rem = t - base;
                                for (k, len) in kinks.iter().zip([lens[1], lens[2]]) {
                                    if rem <= 0.0 {
                                        break;
                                    }
                                    dir += k;
                                    let step = rem.min(len);
                                    u -= step * dir.sin();
                                    v += step * dir.cos();
                                    rem -= step;
                                }
                                if rem > 0.0 {
                                    u -= rem * dir.sin();
                                    v += rem * dir.cos();
                                }
                                (u, v)
                            },
                            n,
                        )
                    }
                    None if shape == HandShape::Open => sampled(
                        *lens,
                        *z + spread,
                        |t| (knuckle.0 + 0.04 * t, knuckle.1 - t),
                        n,
                    ),
                    None => {
                        // A relaxed hand (bug 2026-11-17: the standing
                        // rider's hands looked loose): every joint bent
                        // a little, the middle joint most, the little
                        // finger curled most, as a hand hangs at rest.
                        let k = i as f32;
                        let bend = RELAXED_BEND;
                        let angles = [bend[0] + 0.04 * k, bend[1] + 0.05 * k, bend[2] + 0.02 * k];
                        sampled(
                            *lens,
                            *z,
                            |t| {
                                let (mut u, mut v) = knuckle;
                                let mut a = 0.0;
                                let mut rest = t;
                                for (j, (bent, len)) in angles.iter().zip(lens).enumerate() {
                                    a += bent;
                                    let (su, cv) = a.sin_cos();
                                    if rest <= *len || j == 2 {
                                        return (u + su * rest, v - cv * rest);
                                    }
                                    u += su * len;
                                    v -= cv * len;
                                    rest -= len;
                                }
                                (u, v)
                            },
                            n,
                        )
                    }
                }
            })
            .collect()
    }

    /// The thumb of `shape` on hand `side`: from the palm's front edge.
    /// Round a bar it wraps it against the fingers (bug 2026-11-17, the
    /// hands upside down): behind and under the tops and the flat grips,
    /// over the drops and the TT bars. Over a hood it hooks down the
    /// hood's inner side, forward.
    pub fn thumb(shape: HandShape, side: usize) -> Digit {
        let n = palm_sign(side);
        let base = Vec3::new(n * 0.006, -0.028, -0.034);
        if matches!(shape, HandShape::Hoods | HandShape::Handshake) {
            let at = |p: [f32; 3]| Vec3::new(n * p[0], p[1], p[2]);
            let joints = if shape == HandShape::Hoods {
                HOOD_THUMB
            } else {
                HANDSHAKE_THUMB
            };
            return Digit {
                points: vec![base, at(joints[0]), at(joints[1]), at(joints[2])],
                base_end: 2,
            };
        }
        match bar_centre(shape, side).filter(|_| shape != HandShape::Phone) {
            Some(b) => {
                let r = shape.wrap_radius().unwrap_or(WRAP_RADIUS);
                let on = |z: f32, phi: f32| {
                    let (_, bv, rs) = bar_in_plane(shape, z, r);
                    let rf = rs + FINGER_RADIUS + 0.0008;
                    Vec3::new(b.x + n * rf * phi.cos(), bv + rf * phi.sin(), z)
                };
                let [a, m, e] = WRAP_THUMB_PHI;
                Digit {
                    points: vec![base, on(-0.03, a), on(-0.026, m), on(-0.024, e)],
                    base_end: 2,
                }
            }
            None if shape == HandShape::Relaxed => Digit {
                // Resting along the index finger's side.
                points: vec![
                    base,
                    Vec3::new(n * 0.017, -0.052, -0.047),
                    Vec3::new(n * 0.026, -0.075, -0.05),
                    Vec3::new(n * 0.029, -0.104, -0.043),
                ],
                base_end: 2,
            },
            None => {
                let curl = match shape {
                    HandShape::Open => 0.0,
                    _ => 1.0,
                };
                Digit {
                    points: vec![
                        base,
                        Vec3::new(n * (0.016 + 0.004 * curl), -0.05, -0.05),
                        Vec3::new(n * (0.022 + 0.008 * curl), -0.066, -0.058),
                        Vec3::new(n * (0.024 + 0.012 * curl), -0.08, -0.06),
                    ],
                    base_end: 2,
                }
            }
        }
    }
}

/// The gloves' cuffs (2026-11-28, the user: "whats the black cloth at
/// the end of the arm? that does not look right"): a thin shell over the
/// wrist and the end of the forearm, on the forearm's node (so it moves
/// with the arm, never standing off it when the wrist bends, and widens
/// with the arm's girth), tapering with the arm a few millimetres over
/// the skin, its end over the wrist rounded in round the heel of the hand
/// (the glove's palm comes out of it), its top a soft rolled edge closing
/// onto the skin; the winter glove's longer, with a tab.
pub mod glove {
    use super::{Parts, body};
    use crate::mesh::{Cap, Ring};
    use glam::{Quat, Vec3};

    /// A glove's cuff: how far it reaches up the forearm from the wrist
    /// and how far it stands off the skin (m); whether it has a tab.
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct Cuff {
        pub len: f32,
        pub off: f32,
        pub tab: bool,
    }

    pub const MITT: Cuff = Cuff {
        len: 0.012,
        off: 0.002,
        tab: false,
    };
    pub const GEL: Cuff = Cuff {
        len: 0.016,
        off: 0.0022,
        tab: false,
    };
    pub const FULL: Cuff = Cuff {
        len: 0.022,
        off: 0.0025,
        tab: false,
    };
    pub const WINTER: Cuff = Cuff {
        len: 0.05,
        off: 0.0035,
        tab: true,
    };
    pub const ALL: [Cuff; 4] = [MITT, GEL, FULL, WINTER];

    /// Radii on the near forearm. The first stretch is the tapered
    /// part under every cuff, then the belly of the muscle and elbow.
    pub(super) const WRIST: f32 = 0.026;
    pub(super) const ELBOW: f32 = 0.0375;
    pub(super) const TAPER: f32 = 0.116;
    pub(super) const TAPER_R: f32 = 0.032;
    pub(super) const BULGE: f32 = body::FOREARM - 0.064;
    pub(super) const BULGE_R: f32 = 0.038;

    /// Skin radius on the same rings as the near mesh, d metres up
    /// the arm from the wrist. The cuff must clear even the first ring.
    pub fn forearm_radius(d: f32) -> f32 {
        let (lo, hi, a, b) = if d < TAPER {
            (0., TAPER, WRIST, TAPER_R)
        } else if d < BULGE {
            (TAPER, BULGE, TAPER_R, BULGE_R)
        } else {
            (BULGE, body::FOREARM, BULGE_R, ELBOW)
        };
        a + (b - a) * ((d - lo) / (hi - lo)).clamp(0., 1.)
    }

    /// How far below the wrist the cuff's rounded end reaches (m).
    pub const END_DEPTH: f32 = 0.011;

    /// The cuff `c` round the forearm whose wrist (rest pose) is at
    /// `wrist`, on the side whose palm faces `ns`·x, with `sides` sides.
    pub fn cuff(p: &mut Parts, wrist: Vec3, c: Cuff, ns: f32, sides: u32) {
        // The arm hangs along −y at rest: rings like the forearm's own
        // (the same axis, so the same facets), from the top down.
        let ring = |d: f32, r: f32| Ring::circle(wrist + Vec3::Y * d, Vec3::NEG_Y, r);
        let at = |d: f32, extra: f32| ring(d, forearm_radius(d) + extra);
        let rings = [
            // The soft edge onto the skin, the rolled rim.
            at(c.len + 0.004, 0.0006),
            at(c.len, c.off + 0.001),
            // The heel of the hand fills the end. Use its hidden
            // ring's triangles for the visible joints instead.
            at(-0.002, c.off),
        ];
        p.slot("glove").loft(
            &rings,
            sides,
            false,
            Cap::Open,
            Cap::Point(wrist - Vec3::Y * END_DEPTH),
        );
        if c.tab {
            // The strap's tab on the back of the wrist.
            let d = c.len - 0.013;
            p.slot("glove").cuboid(
                wrist + Vec3::new(-ns * (forearm_radius(d) + c.off + 0.0012), d, 0.0),
                Vec3::new(0.0015, 0.009, 0.012),
                Quat::IDENTITY,
            );
        }
    }
}

/// The face on the head (2026-11-17: "give the rider a mouth … and ears,
/// eyes etc."; spec §14 Phase 4, 4N *Face*): eyes in their sockets under
/// lids, eyebrows (in the hair's colour, greying with it), ears, the
/// lips (paint slot `lips`), a chin; always shown, near model only (the
/// far head stays plain).
pub const FACE: &str = "face_features";

/// Where the face's parts sit (rest-pose model coordinates, from the
/// skull's centre, [`skull_centre`]), for the model and its tests.
pub mod face {
    /// The eyes' centres (x either side; the pupils on the eyes' fronts:
    /// `crate::faces::at`), behind the round glasses' lenses.
    pub const EYE: [f32; 3] = [0.0315, 0.005, -0.0885];
    pub const EYE_RADII: [f32; 3] = [0.0135, 0.0047, 0.0035];
    /// The eyebrows, above the round glasses' rims.
    pub const BROW: [f32; 3] = [0.031, 0.0275, -0.097];
    /// The ears' centres, behind the glasses' temples, under the helmet.
    pub const EAR: [f32; 3] = [0.078, -0.018, -0.006];
    pub const EAR_RADII: [f32; 3] = [0.0065, 0.0235, 0.009];
    /// The lips' centre on the sculpted face (4N *Faces*; `crate::faces`
    /// places the lips, its tests hold this against the model): where the
    /// status sign's X is (`wear/mark-mouth-cross`, moved by
    /// [`MOUTH_SIGN_SHIFT`]).
    pub const MOUTH: [f32; 3] = [0.0, -0.056, -0.0995];
    /// The closed lips' half extent (both lips, Q24).
    pub const MOUTH_RADII: [f32; 3] = [0.0245, 0.0085, 0.003];
    /// How far the status sign's X (`wear/mark-mouth-cross`, modelled at
    /// the mouth of the first face, v4.47) is moved in the head's frame to
    /// sit over the sculpted face's mouth, which lies lower and 16 mm
    /// further forward (the renderer applies it).
    pub const MOUTH_SIGN_SHIFT: [f32; 3] = [0.0, -0.004, -0.018];
    /// The sport glasses' shield: an arc round the head's axis with these
    /// half-axes to the side and to the front (m).
    pub const SPORT_GLASSES: (f32, f32) = (0.084, 0.100);
    /// The round glasses: a lens' centre (x either side) and its radius.
    pub const ROUND_GLASSES: ([f32; 3], f32) = ([0.032, 0.006, -0.1035], 0.019);
    /// The two lips (Phase 4 Q24, v5.27): centre (from [`MOUTH`]) and
    /// radii of the upper and the lower lip; closed they meet where the
    /// one lips ellipsoid of v4.47 was (overlapping by 1 mm).
    pub const UPPER_LIP: ([f32; 3], [f32; 3]) = ([0.0, 0.0025, 0.0], [0.019, 0.0029, 0.0055]);
    pub const LOWER_LIP: ([f32; 3], [f32; 3]) = ([0.0, -0.0025, -0.0003], [0.018, 0.0031, 0.0058]);
    /// The dark inside of the mouth, hidden in the closed lips and seen
    /// between them while they open: centre (from [`MOUTH`]) and radii. It
    /// is there twice, in the lips' node and in the lower lip's (dropping
    /// with it), so the two fill the gap at every opening.
    pub const MOUTH_INSIDE: ([f32; 3], [f32; 3]) = ([0.0, 0.0, 0.0012], [0.0125, 0.0036, 0.0032]);
    /// How far the lower lip drops (m) and moves back (m) when the mouth
    /// is fully open while speaking.
    pub const LIP_DROP_M: f32 = 0.0065;
    pub const LIP_BACK_M: f32 = 0.0008;
    /// The jaw with the chin (bug 2026-11-25, 4N *Fixed (v5.98)*): centre,
    /// radii and the tilt about x (rad; the chin forward at the bottom) of
    /// one ellipsoid whose centre lies inside the skull, under the lips
    /// and inside every beard, clear of the helmet straps.
    pub const JAW: ([f32; 3], [f32; 3], f32) = ([0.0, -0.066, -0.032], [0.044, 0.03, 0.05], 0.3);
    /// The older riders' softer jaw (from the 60s, 4N N3): centre (x either
    /// side) and radii of an ellipsoid along the jaw's lower edge.
    pub const SOFTER_JAW: ([f32; 3], [f32; 3]) = ([0.03, -0.076, -0.03], [0.016, 0.013, 0.024]);
}

/// The lips' node under [`FACE`] (Phase 4 Q24): its origin at the mouth's
/// centre [`face::MOUTH`]; holds the upper lip and the mouth's inside.
pub const LIPS: &str = "face_lips";
/// The lower lip under [`LIPS`]: dropped while the rider speaks
/// ([`lower_lip_offset`]).
pub const LIP_LOWER: &str = "face_lip_lower";

/// Where the lower lip sits for the mouth open by `open` (0 closed … 1
/// fully open while speaking): an offset in the [`LIPS`] node's frame.
pub fn lower_lip_offset(open: f32) -> Vec3 {
    let k = open.clamp(0.0, 1.0);
    Vec3::new(0.0, -face::LIP_DROP_M * k, face::LIP_BACK_M * k)
}

/// The bib's seat on the pelvis (spec 2.6): rings from the hips up to
/// just over the hip joints as (y, half width, half depth, z), m, closed
/// at the bottom in a point [`SEAT_BOTTOM`] and flat at the top (the
/// jersey over it). The hip joints lie inside it and the thighs' domes
/// meet it (bug 2026-11-19: its top was level with the joints and
/// narrower than the bent thighs' tops; `crate::hips` checks it).
pub const SEAT: [[f32; 4]; 3] = [
    // Taper the padding into both thighs below the hip joints.
    // The bottom point stays against the saddle.
    [-0.075, 0.107, 0.066, 0.007],
    [-0.035, 0.144, 0.090, 0.016],
    [0.014, 0.134, 0.082, 0.028],
];

/// The seat's lowest point (m, under the hips' centre).
pub const SEAT_BOTTOM: f32 = -0.11;

/// How much the skinsuit's seat stands out of the bib's (m).
pub const SUIT_SEAT: f32 = 0.005;

/// The sides of the seat's loft.
pub fn seat_sides(detail: Detail) -> u32 {
    detail.sides() + 2
}

/// The thigh's closed top (spec 2.6, 4N; bug 2026-11-19 "the legs of the
/// rider are not connected to the body"): the leg's first rings as
/// (height above the hip joint, radius), m, before shaping the near
/// model's second ring to meet the seat. Closed by a dome to
/// [`THIGH_DOME`] above the joint, widening to the thigh. The thigh
/// turns about the joint, so the dome stays in the seat and under the
/// jersey in every pose: no open tube end beside the seat.
pub const THIGH_TOP: [[f32; 2]; 2] = [[0.01, 0.038], [-0.02, 0.052]];

/// The top of the thigh's dome above the hip joint (m).
pub const THIGH_DOME: f32 = 0.032;

/// The hip plates (spec §14 Phase 8 T6): (|x| of the outer face, its
/// half thickness, centre (y, z), half size (y, z)). Outside the widest
/// thigh (a skinsuit's) by a few millimetres: the thighs turn about the x
/// axis, so they never cut through.
pub const HIP_PLATE: (f32, f32, [f32; 2], [f32; 2]) = (0.178, 0.0015, [-0.07, 0.0], [0.03, 0.05]);

/// A kit variant of the rider model: a catalogue item's `model` (spec 4C,
/// `assets/parts.toml`, slot = a kit slot), and the nodes it shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Variant {
    pub id: &'static str,
    pub slot: &'static str,
    pub nodes: &'static [&'static str],
}

const fn var(id: &'static str, slot: &'static str, nodes: &'static [&'static str]) -> Variant {
    Variant { id, slot, nodes }
}

/// Every kit variant of the rider generator.
pub const VARIANTS: &[Variant] = &[
    var("helmet-light", "helmet", &[opt::HELMET_LIGHT]),
    var("helmet-aero-road", "helmet", &[opt::HELMET_AERO_ROAD]),
    var("helmet-tt", "helmet", &[HELMET_AERO]),
    var("helmet-red-fedora", "helmet", &[opt::HELMET_RED_FEDORA]),
    var(
        "helmet-christmas-hat",
        "helmet",
        &[opt::HELMET_CHRISTMAS_HAT],
    ),
    var("cap-cotton", "cap", &[CAP]),
    var(
        "jersey-long-sleeve",
        "jersey",
        &[
            opt::SLEEVE_UPPER[0],
            opt::SLEEVE_UPPER[1],
            opt::SLEEVE_LONG[0],
            opt::SLEEVE_LONG[1],
        ],
    ),
    var(
        "jersey-aero",
        "jersey",
        &[opt::SLEEVE_UPPER[0], opt::SLEEVE_UPPER[1]],
    ),
    var(
        "skinsuit",
        "jersey",
        &[
            opt::SLEEVE_UPPER[0],
            opt::SLEEVE_UPPER[1],
            opt::SUIT_PELVIS,
            opt::SUIT_THIGH[0],
            opt::SUIT_THIGH[1],
        ],
    ),
    var(
        "shorts-tights",
        "shorts",
        &[
            opt::TIGHTS_THIGH[0],
            opt::TIGHTS_THIGH[1],
            opt::TIGHTS_SHIN[0],
            opt::TIGHTS_SHIN[1],
        ],
    ),
    var(
        "shorts-aero",
        "shorts",
        &[opt::SHORTS_LONG[0], opt::SHORTS_LONG[1]],
    ),
    var(
        "socks-tall",
        "socks",
        &[opt::SOCK_TALL[0], opt::SOCK_TALL[1]],
    ),
    var(
        "socks-aero",
        "socks",
        &[opt::SOCK_AERO[0], opt::SOCK_AERO[1]],
    ),
    var(
        "shoes-race",
        "shoes",
        &[opt::SHOE_RACE[0], opt::SHOE_RACE[1]],
    ),
    var(
        "shoes-overshoes",
        "shoes",
        &[opt::OVERSHOE[0], opt::OVERSHOE[1]],
    ),
    var(
        "gloves-gel",
        "gloves",
        &[
            opt::GLOVE_GEL[0],
            opt::GLOVE_GEL[1],
            opt::GLOVE_GEL_CUFF[0],
            opt::GLOVE_GEL_CUFF[1],
        ],
    ),
    var(
        "gloves-full",
        "gloves",
        &[
            opt::GLOVE_FULL[0],
            opt::GLOVE_FULL[1],
            opt::GLOVE_FULL_CUFF[0],
            opt::GLOVE_FULL_CUFF[1],
        ],
    ),
    var(
        "gloves-winter",
        "gloves",
        &[
            opt::GLOVE_WINTER[0],
            opt::GLOVE_WINTER[1],
            opt::GLOVE_WINTER_CUFF[0],
            opt::GLOVE_WINTER_CUFF[1],
        ],
    ),
    var(
        ocw_core::glasses::PAIRS[0].model,
        ocw_core::glasses::SLOT,
        &[opt::GLASSES_PAIRS[0]],
    ),
    var(
        ocw_core::glasses::PAIRS[1].model,
        ocw_core::glasses::SLOT,
        &[opt::GLASSES_PAIRS[1]],
    ),
    var(
        ocw_core::glasses::PAIRS[2].model,
        ocw_core::glasses::SLOT,
        &[opt::GLASSES_PAIRS[2]],
    ),
    var(
        ocw_core::glasses::PAIRS[3].model,
        ocw_core::glasses::SLOT,
        &[opt::GLASSES_PAIRS[3]],
    ),
    var(
        ocw_core::glasses::PAIRS[4].model,
        ocw_core::glasses::SLOT,
        &[opt::GLASSES_PAIRS[4]],
    ),
    var(
        ocw_core::glasses::PAIRS[5].model,
        ocw_core::glasses::SLOT,
        &[opt::GLASSES_PAIRS[5]],
    ),
    var(
        ocw_core::glasses::PAIRS[6].model,
        ocw_core::glasses::SLOT,
        &[opt::GLASSES_PAIRS[6]],
    ),
    // The self-tinting lens (4C): no node of its own – the renderer tints
    // the lens of whatever glasses are worn.
    var(
        ocw_core::glasses::SELF_TINTING_MODEL,
        ocw_core::glasses::LENS_SLOT,
        &[],
    ),
];

/// The kit variant `id`.
pub fn variant(id: &str) -> Option<&'static Variant> {
    VARIANTS.iter().find(|v| v.id == id)
}

/// The nodes of a kit slot's base item (the free base kit), replaced by a
/// variant of that slot; slots without (jersey, shorts, socks, cap) show
/// their variants over the base model.
pub fn base_nodes(slot: &str) -> &'static [&'static str] {
    match slot {
        "helmet" => &[HELMET_ROAD],
        "shoes" => &opt::SHOE_ROAD,
        "gloves" => &opt::GLOVE_MITT_ALL,
        _ => &[],
    }
}

/// The kit slots of the variants.
pub const KIT_SLOTS: [&str; 9] = [
    "jersey", "shorts", "socks", "shoes", "gloves", "helmet", "cap", "glasses", "lens",
];

/// Every optional node: shown only when the look chooses it.
pub fn optional() -> Vec<&'static str> {
    let mut v: Vec<&'static str> = VARIANTS
        .iter()
        .flat_map(|v| v.nodes.iter().copied())
        .chain(KIT_SLOTS.iter().flat_map(|s| base_nodes(s).iter().copied()))
        .chain([
            KIT_BAND,
            KIT_SASH,
            POCKETS,
            POCKET_BAND,
            opt::GLASSES_SPORT,
            opt::GLASSES_ROUND,
        ])
        .chain(crate::hair::PIECES.iter().copied())
        // Every face shape's face, lines, jaw and facial hair (4N Q35).
        .chain(all_face_nodes().flat_map(|f| {
            [f.features, f.jaw, f.liner]
                .into_iter()
                .chain(f.lines)
                .chain(f.beards)
                .chain(f.moustaches)
        }))
        .chain(opt::SHOULDERS)
        .chain(opt::HIP_NUMBER)
        .chain(HAIR_BARE.iter().map(|(_, b)| *b))
        .chain([opt::HAIR_FRINGE, opt::HAIR_FRINGE_BARE])
        .collect();
    v.sort_unstable();
    v.dedup();
    v
}

/// The helmet taken off (spec §14 Phase 4, 4N Q28, decided 2026-11-17:
/// "show without helmet. hang helmet on a hook on the wall"): a pseudo
/// kit id; with it in a look's kit [`visible`] shows no helmet or cap and
/// the bare-head hair ([`HAIR_BARE`]).
pub const HELMET_OFF: &str = "helmet-off";

/// Only the helmet taken off, the cap kept (spec 9.2.1 Q3: the portrait
/// shows the head without the helmet, "glasses and cap stay as worn"): a
/// pseudo kit id; with it [`visible`] shows no helmet, a worn cap with the
/// hair under it, and without a cap the bare-head hair as [`HELMET_OFF`].
pub const HELMET_HIDDEN: &str = "helmet-hidden";

/// Every hair piece and its bare-head shape (not pressed under a helmet:
/// its full volume; `crate::hair`, [`crate::hair::Fit::Bare`]).
pub const HAIR_BARE: [(&str, &str); 28] = [
    (opt::HAIR_CAP, "hair_cap_bare"),
    (opt::HAIR_BUZZ, "hair_buzz_bare"),
    (opt::HAIR_LONG, "hair_long_bare"),
    (opt::HAIR_TAIL, "hair_tail_bare"),
    (opt::HAIR_BUN, "hair_bun_bare"),
    (opt::HAIR_SHAVED, "hair_shaved_bare"),
    (opt::HAIR_CREW_CUT, "hair_crew_cut_bare"),
    (opt::HAIR_TEXTURED, "hair_textured_bare"),
    (opt::HAIR_SIDE_PART, "hair_side_part_bare"),
    (opt::HAIR_CURLS, "hair_curls_bare"),
    (opt::HAIR_AFRO, "hair_afro_bare"),
    (opt::HAIR_PIXIE, "hair_pixie_bare"),
    (opt::HAIR_MID, "hair_mid_bare"),
    (opt::HAIR_LONG_CURLY, "hair_long_curly_bare"),
    (opt::HAIR_TAIL_LOW, "hair_tail_low_bare"),
    (opt::HAIR_BRAID, "hair_braid_bare"),
    (opt::HAIR_BRAIDS, "hair_braids_bare"),
    (opt::HAIR_BUN_LOW, "hair_bun_low_bare"),
    (opt::HAIR_LOCS, "hair_locs_bare"),
    (opt::HAIR_ROWS, "hair_cornrows_bare"),
    (opt::HAIR_FRENCH_BRAID, "hair_french_braid_bare"),
    (opt::HAIR_BOXER_BRAIDS, "hair_boxer_braids_bare"),
    (opt::HAIR_BUN_MESSY, "hair_bun_messy_bare"),
    (opt::HAIR_BUN_BRAIDED, "hair_bun_braided_bare"),
    (opt::HAIR_HALF_UP, "hair_half_up_bare"),
    (opt::HAIR_BOB, "hair_bob_bare"),
    (opt::HAIR_BOB_LONG, "hair_bob_long_bare"),
    (opt::HAIR_LONG_WAVY, "hair_long_wavy_bare"),
];

/// The bare-head shape of hair piece `piece`.
pub fn bare_of(piece: &str) -> Option<&'static str> {
    HAIR_BARE.iter().find(|(p, _)| *p == piece).map(|(_, b)| *b)
}

/// The nodes of hair style `i` without a helmet.
pub fn hair_nodes_bare(i: u8) -> Vec<&'static str> {
    hair_nodes(i).iter().filter_map(|n| bare_of(n)).collect()
}

/// The nodes of hair style `i` (`ocw_core::character::HAIR_STYLES`): its
/// one piece (`crate::hair::piece`; none for *Bald*).
pub fn hair_nodes(i: u8) -> &'static [&'static str] {
    match crate::hair::piece(i) {
        None => &[],
        Some(p) => {
            let k = crate::hair::PIECES
                .iter()
                .position(|q| *q == p)
                .expect("a piece");
            std::slice::from_ref(&crate::hair::PIECES[k])
        }
    }
}

/// The optional nodes shown for a look: the kit `variants` (rider variant
/// ids of the worn items; slots without one wear the base item) and the
/// character's hair, face and glasses (the cycling glasses of the kit are
/// worn instead of the character's free ones; a TT helmet's visor replaces
/// all glasses, and no cap is worn under it: its brim would cut through the
/// visor, spec §2.6 v3.40). The kit patterns are drawn by the renderer's gear shader
/// (spec §14 Phase 8 T6, `ocw_core::kit`): the chest band and sash nodes
/// of W4 stay in the model for older apps but are never shown.
pub fn visible(character: &ocw_core::Character, variants: &[&str]) -> Vec<&'static str> {
    let c = character.validated();
    // The helmet off (Q28): no helmet, no cap. Only the helmet (9.2.1 Q3):
    // the cap stays; without one the head is bare too.
    let hidden = variants.contains(&HELMET_HIDDEN);
    let cap = variants
        .iter()
        .filter_map(|id| variant(id))
        .any(|v| v.slot == "cap");
    let bare = variants.contains(&HELMET_OFF) || (hidden && !cap);
    let mut out: Vec<&'static str> = Vec::new();
    for slot in KIT_SLOTS {
        if ((bare || hidden) && slot == "helmet") || (bare && slot == "cap") {
            continue;
        }
        match variants
            .iter()
            .filter_map(|id| variant(id))
            .find(|v| v.slot == slot)
        {
            Some(v) => out.extend(v.nodes),
            None => out.extend(base_nodes(slot)),
        }
    }
    // The back pockets on every jersey but the skinsuit (its band in the
    // pattern colour is the renderer's choice: the jersey designer's).
    if !out.contains(&opt::SUIT_PELVIS) {
        out.push(POCKETS);
    }
    if bare {
        out.extend(hair_nodes_bare(c.hair));
    } else {
        out.extend(hair_nodes(c.hair));
    }
    // The fringe on any style (4S F4); not on a bald head.
    if c.fringe && !hair_nodes(c.hair).is_empty() {
        out.push(if bare {
            opt::HAIR_FRINGE_BARE
        } else {
            opt::HAIR_FRINGE
        });
    }
    // The face's shape (4N Q35 (b)), its facial hair (N6) and the age's
    // face (N3).
    let face = face_nodes(c.face);
    out.push(face.features);
    if c.moustache > 0 {
        out.extend(face.moustaches.get(c.moustache as usize - 1));
    }
    if c.beard > 0 {
        out.extend(face.beards.get(c.beard as usize - 1));
    }
    match c.age.face_lines() {
        0 => {}
        1 => out.push(face.lines[0]),
        _ => out.push(face.lines[1]),
    }
    if c.age.soft_jaw() {
        out.push(face.jaw);
    }
    // The eyeliner of the make-up (4S F3).
    if c.eyeliner > 0 {
        out.push(face.liner);
    }
    // The base body's shoulders (N2, 4S F2; the chest is the torso's
    // own shape, `crate::figure::Chest`).
    out.push(shoulders_node(c.base));
    // No cap under the hats either: its brim would stand out under the
    // fedora's brim and the Christmas hat's fur (spec 4C *Free kit items*).
    if out.contains(&opt::HELMET_RED_FEDORA) || out.contains(&opt::HELMET_CHRISTMAS_HAT) {
        out.retain(|n| *n != CAP);
    }
    if out.contains(&HELMET_AERO) {
        out.retain(|n| *n != CAP && !opt::GLASSES_PAIRS.contains(n));
    } else if !out.iter().any(|n| opt::GLASSES_PAIRS.contains(n)) {
        out.extend(match c.glasses {
            1 => Some(opt::GLASSES_SPORT),
            2 => Some(opt::GLASSES_ROUND),
            _ => None,
        });
    }
    out
}

/// The shoulders' caps of base body `b` (4N N2, 4S F2).
pub fn shoulders_node(b: ocw_core::BaseBody) -> &'static str {
    let k = ocw_core::BaseBody::ALL
        .iter()
        .position(|x| *x == b)
        .unwrap_or(0);
    opt::SHOULDERS[k]
}

/// The look of the shipped model and of the far LOD: the base kit and
/// the default character.
pub fn base_visible() -> Vec<&'static str> {
    visible(&ocw_core::Character::default(), &[])
}

/// The body region of node `i` (spec §14 Phase 8 T6: where a garment's
/// pattern and race number go): from the nearest rig node at or above it.
pub fn body_region(m: &Model, i: usize) -> ocw_core::kit::BodyRegion {
    use ocw_core::kit::BodyRegion;
    let mut at = Some(i);
    while let Some(n) = at {
        let name = m.nodes[n].name.as_str();
        let region = if name.starts_with("glove_") {
            // The gloves' cuffs ride on the forearms, but are the gloves.
            Some(BodyRegion::Hand)
        } else if name == PELVIS || name == TORSO {
            Some(BodyRegion::Torso)
        } else if name == HEAD || name == NECK {
            Some(BodyRegion::Head)
        } else if UPPER_ARM.contains(&name) || FOREARM.contains(&name) {
            Some(BodyRegion::Arm)
        } else if HAND.contains(&name) {
            Some(BodyRegion::Hand)
        } else if THIGH.contains(&name) || SHIN.contains(&name) {
            Some(BodyRegion::Leg)
        } else if FOOT.contains(&name) {
            Some(BodyRegion::Foot)
        } else {
            None
        };
        if let Some(r) = region {
            return r;
        }
        at = m.nodes[n].parent;
    }
    BodyRegion::Torso
}

/// The rig nodes whose meshes (and kit over them) get the body build's
/// girth: the torso and the limbs, not the head, hands and feet.
pub const GIRTH_NODES: [&str; 10] = [
    PELVIS,
    TORSO,
    THIGH[0],
    THIGH[1],
    SHIN[0],
    SHIN[1],
    UPPER_ARM[0],
    UPPER_ARM[1],
    FOREARM[0],
    FOREARM[1],
];

/// The nearest rig node at or above node `i`.
pub(crate) fn rig_node(m: &Model, i: usize) -> Option<usize> {
    rig_of(m, i)
}

/// The nearest rig node at or above node `i`.
fn rig_of(m: &Model, i: usize) -> Option<usize> {
    let mut at = Some(i);
    while let Some(n) = at {
        if REQUIRED.contains(&m.nodes[n].name.as_str()) {
            return Some(n);
        }
        at = m.nodes[n].parent;
    }
    None
}

/// The girth of rig node `name` for the character `c` (spec 4C, 4N,
/// 4S F2): x and z of its meshes (the limbs hang along −y at rest). The
/// shape's torso girth on the torso and pelvis (the same on both: the
/// jersey over the bib), deeper with the age – the base body's outline
/// (waist, hips, shoulders) is its figure's ([`crate::figure`]); the
/// shape's limb girth times the base body's on the limbs; the base body's
/// neck, hands and feet (all three axes); 1 on the head.
pub fn girth_of(name: &str, c: &ocw_core::Character) -> Vec3 {
    let c = c.validated();
    let (torso, limbs) = c.shape.girth();
    let (middle, muscle) = c.age.body();
    let p = crate::figure::proportions(c.base);
    let l = limbs * muscle;
    if name == NECK {
        // The neck follows part of the torso's girth (bug 2026-11-28).
        let k = (1.0 + neck::GIRTH_SHARE * (torso - 1.0)) * p.neck;
        return Vec3::new(k, 1.0, k);
    }
    let limb = |k: f32| Vec3::new(l * k, 1.0, l * k);
    if name == PELVIS || name == TORSO {
        Vec3::new(torso, 1.0, torso * middle)
    } else if THIGH.contains(&name) {
        limb(p.thigh)
    } else if SHIN.contains(&name) {
        limb(p.shin)
    } else if UPPER_ARM.contains(&name) {
        limb(p.upper_arm)
    } else if FOREARM.contains(&name) {
        limb(p.forearm)
    } else if HAND.contains(&name) {
        Vec3::splat(p.hands)
    } else if FOOT.contains(&name) {
        Vec3::splat(p.feet)
    } else {
        Vec3::ONE
    }
}

/// The scale of node `i`'s meshes for the character `c` (spec 4C, 4N;
/// [`girth_of`] its rig node); about [`girth_centre`].
pub fn girth(m: &Model, i: usize, c: &ocw_core::Character) -> Vec3 {
    rig_of(m, i).map_or(Vec3::ONE, |r| girth_of(&m.nodes[r].name, c))
}

/// The point node `i`'s meshes are scaled about (node `i`'s frame): the
/// torso's pivot for the torso and pelvis and what they carry, so the
/// bib on the pelvis and the jersey on the torso grow together (the
/// layers' fit, `crate::clothing`); the joint of a limb.
pub fn girth_centre(m: &Model, i: usize) -> Vec3 {
    let Some(r) = rig_of(m, i) else {
        return Vec3::ZERO;
    };
    let name = m.nodes[r].name.as_str();
    // Hands about the grip (they stay on the bar), feet about the cleat
    // (on the pedal; 4S F2: smaller hands and feet).
    let end = if HAND.contains(&name) {
        Some(GRIP)
    } else if FOOT.contains(&name) {
        Some(CLEAT)
    } else {
        None
    };
    let at = if name == PELVIS || name == TORSO {
        // The pivot in the pelvis's frame.
        let pelvis = if name == PELVIS {
            r
        } else {
            m.nodes[r].parent.unwrap_or(r)
        };
        m.world(pelvis).transform_point3(v(body::TORSO_PIVOT))
    } else if let Some(k) = end.and_then(|e| {
        (0..m.nodes.len())
            .find(|&k| m.nodes[k].parent == Some(r) && e.contains(&m.nodes[k].name.as_str()))
    }) {
        m.world(k).transform_point3(Vec3::ZERO)
    } else {
        m.world(r).transform_point3(Vec3::ZERO)
    };
    m.world(i).inverse().transform_point3(at)
}

/// The node translation of node `i` for the character `c` (its rest
/// translation otherwise): the upper arms sit on the torso's shoulders,
/// which the torso's girth moves in or out (spec §14 Phase 4, 4N: no
/// arms standing off a thin body or sunk into a heavy one). The poses
/// only turn the joints, so the arms keep it.
///
/// The same for the thighs: the hip joints sit in the seat, which the
/// pelvis's girth widens or narrows (bug 2026-11-19: on a thin body the
/// thighs' tops stood half outside the narrow seat, on a heavy one deep
/// inside it). The pose's rig follows ([`crate::pose::RiderRig::for_body`]),
/// so the feet stay on the pedals.
pub fn node_translation(m: &Model, i: usize, c: &ocw_core::Character) -> Vec3 {
    let t = node_translation_girth(m, i, c);
    let name = m.nodes[i].name.as_str();
    // The base body's shoulders and hips (4N N2, 4S F2).
    let p = crate::figure::proportions(c.validated().base);
    if UPPER_ARM.contains(&name) {
        Vec3::new(t.x * p.shoulder_joints(), t.y, t.z)
    } else if THIGH.contains(&name) {
        Vec3::new(t.x * p.hip_joints(), t.y, t.z)
    } else {
        t
    }
}

/// [`node_translation`] with the build's girth only, without the base
/// body's spread of shoulders and hips: the frame of the unshaped model,
/// in which the layer checks (`crate::clothing`, `crate::hips`) compare
/// the bib, the seat and the thighs – the figure's outline
/// ([`crate::figure::warp`]) scales the seat by the hips' factor just as
/// the spread moves the hip joints, so what holds there holds for every
/// base body.
pub fn node_translation_girth(m: &Model, i: usize, c: &ocw_core::Character) -> Vec3 {
    let node = &m.nodes[i];
    let name = node.name.as_str();
    if !UPPER_ARM.contains(&name) && !THIGH.contains(&name) {
        return node.translation;
    }
    let g = girth_of(TORSO, c);
    Vec3::new(
        node.translation.x * g.x,
        node.translation.y,
        node.translation.z,
    )
}

/// The mesh transform of node `i` for the character `c`: its girth
/// about [`girth_centre`] as (scale, translation) in node `i`'s frame.
pub fn girth_transform(m: &Model, i: usize, c: &ocw_core::Character) -> (Vec3, Vec3) {
    let s = girth(m, i, c);
    if s == Vec3::ONE {
        return (s, Vec3::ZERO);
    }
    let centre = girth_centre(m, i);
    (s, centre - s * centre)
}

/// Adds node `name` under `parent` (at the parent's origin) with the
/// shapes `f` builds (rest-pose model coordinates).
/// The node of hair piece `k` (`crate::hair::PIECES`) worn with `fit`:
/// near, what sits on the head in the node and each swinging lock as a
/// chain of joint nodes below it ([`swing_node`]); far, the first
/// generated shapes.
#[allow(clippy::too_many_arguments)]
fn hair_node(
    m: &mut Model,
    name: &str,
    head: usize,
    hi: bool,
    fit: crate::hair::Fit,
    k: usize,
    skull: Vec3,
    detail: Detail,
) {
    if !hi {
        opt_node(m, name, head, |p| {
            crate::hair::far::piece(p, k, skull, detail, fit == crate::hair::Fit::Bare)
        });
        return;
    }
    let piece = &crate::hair::pieces()[usize::from(fit == crate::hair::Fit::Bare)][k];
    let node = opt_node(m, name, head, |p| *p = piece.parts.clone());
    for (c, chain) in piece.chains.iter().enumerate() {
        let mut parent = node;
        for (j, (joint, seg)) in chain.joints.iter().zip(&chain.segments).enumerate() {
            let local = m.world(parent).inverse().transform_point3(*joint);
            let i = m.add(Node::new(&swing_node(name, c, j), Some(parent), local));
            seg.clone().attach(m, i);
            parent = i;
        }
    }
}

/// The name of joint `j` of swinging lock `c` of hair piece `piece` (4S
/// F4): `hair_tail_sw0_1`; each joint is the child of the one before,
/// the first of the piece's node.
pub fn swing_node(piece: &str, c: usize, j: usize) -> String {
    format!("{piece}_sw{c}_{j}")
}

/// The swinging locks of a hair piece's node in `m` (4S F4): per lock its
/// joints' node indices from the root down (empty: nothing swings; the
/// far model and the styles without a tail or a braid).
pub fn swing_chains(m: &Model, piece: &str) -> Vec<Vec<usize>> {
    (0..)
        .map(|c| {
            (0..crate::hair::SWING_SEGMENTS)
                .map_while(|j| m.node(&swing_node(piece, c, j)))
                .collect::<Vec<_>>()
        })
        .take_while(|v: &Vec<usize>| !v.is_empty())
        .collect()
}

/// How far (m) the calf's skin reaches down into the standard sock.
const CALF_INSIDE: f32 = 0.02;
/// How much wider (share of the calf's radius) a sock is than the calf
/// at least, so the calf never shows through it.
const SOCK_FIT: f32 = 0.03;

/// The section of the calf (the skin's rings `calf`, knee first) at
/// `y`: the loft's ring there, point for point.
pub fn calf_ring(calf: &[Ring], y: f32) -> Ring {
    let k = calf
        .windows(2)
        .position(|w| y <= w[0].centre.y && y >= w[1].centre.y)
        .unwrap_or(calf.len() - 2);
    let (a, b) = (calf[k], calf[k + 1]);
    a.lerp(
        &b,
        ((a.centre.y - y) / (a.centre.y - b.centre.y)).clamp(0.0, 1.0),
    )
}

/// A sock over the calf (bug 2026-12-19: holes at the back of its top):
/// at each `(height above the ankle, radius)` of `rings` (top first) the
/// calf's own ring there, widened to the radius (at least by
/// [`SOCK_FIT`]), so the sock follows the calf's backward bulge and its
/// corners lie over the calf's; then to the ankle (`ankle_r`). Seen from
/// above, the few millimetres between the sock's edge and the calf show
/// the calf's skin, which goes on inside the sock (no rim: the rider's
/// triangle budget, `manifest::MAX_TRIANGLES_RIDER`).
fn sock_shell(
    s: &mut Shape,
    calf: &[Ring],
    ankle: Vec3,
    rings: &[(f32, f32)],
    ankle_r: f32,
    n: u32,
) {
    let radius = |r: &Ring| r.u.length();
    let mut out: Vec<Ring> = rings
        .iter()
        .map(|&(h, r)| {
            let c = calf_ring(calf, ankle.y + h);
            c.scaled((r / radius(&c)).max(1.0 + SOCK_FIT))
        })
        .collect();
    let last = out[out.len() - 1];
    out.push(Ring {
        centre: ankle,
        ..last.scaled(ankle_r / radius(&last))
    });
    s.loft(&out, n, false, Cap::Open, Cap::Open);
}

fn opt_node(m: &mut Model, name: &str, parent: usize, f: impl FnOnce(&mut Parts)) -> usize {
    let i = m.add(Node::new(name, Some(parent), Vec3::ZERO));
    let mut p = Parts::new();
    f(&mut p);
    p.attach(m, i);
    i
}

/// [`opt_node`] holding `parts` with `target` as its morph target (the
/// face's female end, 4S F3).
fn morph_node(m: &mut Model, name: &str, parent: usize, parts: &Parts, target: &Parts) -> usize {
    let i = m.add(Node::new(name, Some(parent), Vec3::ZERO));
    parts.clone().attach_morph(target, m, i);
    i
}

/// The centre of the skull (rest-pose model coordinates): what the head
/// wear is built round.
pub fn skull_centre() -> Vec3 {
    v(body::TORSO_PIVOT) + Vec3::Y * (body::TORSO + 0.15) + Vec3::new(0.0, 0.0, -0.015)
}

/// The skull's half-axes (m), round [`skull_centre`].
pub const SKULL_RADII: [f32; 3] = [0.078, 0.105, 0.095];

/// The head's skull (skin).
pub(crate) fn skull_skin(s: &mut Shape, skull: Vec3, detail: Detail) {
    let bands = if detail == Detail::High { 7 } else { 4 };
    let radii = Vec3::from(SKULL_RADII);
    let start = s.positions.len();
    s.ellipsoid(skull, radii, Quat::IDENTITY, bands, detail.sides());
    if detail == Detail::High {
        // The face and scalp overlap just inside the hairline. Shade
        // both sides of that boundary with the same ellipsoid.
        for (i, &v) in s.positions.iter().enumerate().skip(start) {
            s.normals[i] = skull_normal(v - skull);
        }
    }
}

pub(crate) fn skull_normal(q: Vec3) -> Vec3 {
    let r = Vec3::from(SKULL_RADII);
    (q / (r * r)).normalize_or(Vec3::Y)
}

/// The neck's shape (m; bug 2026-11-28, 4N *Fixed: the neck and the
/// jersey*), from side views of riders and artists' anatomy: not a straight
/// tube on a hinge but an oval column a little wider than deep, leaning
/// forward from the shoulders (the nape longer than the throat), slimmer
/// under the skull, carried by its own joint at its base (the last neck
/// vertebra) and bending with the head ([`crate::pose::NECK_SHARE`] of the
/// head's turn; the rest at the head's joint under the skull). Its base
/// lies deep in the jersey's collar, its top deep in the skull, so neither
/// joint shows.
pub mod neck {
    /// The rings from the base up: (height above the neck's joint, z
    /// offset – + towards the back –, half width, half depth).
    pub const RINGS: [[f32; 4]; 5] = [
        [-0.075, 0.02, 0.058, 0.052],
        [-0.03, 0.014, 0.056, 0.05],
        [0.015, 0.008, 0.053, 0.047],
        // The throat recedes into the underside of the jaw. Moving
        // the front back before the turn also keeps the face grid
        // from forming a second chin where it meets the neck.
        [0.06, 0.0045, 0.048, 0.044],
        [0.1, -0.003, 0.047, 0.044],
    ];
    /// The rounded top inside the skull above the neck's joint.
    pub const TOP: f32 = 0.125;
    /// The jersey's collar round the neck's base: (height above the neck's
    /// joint, half width, half depth, z offset), and how deep its opening
    /// dips under the joint (the trapezius slopes up to it from the
    /// shoulders).
    pub const COLLAR: [f32; 4] = [-0.015, 0.072, 0.064, 0.012];
    pub const COLLAR_DIP: f32 = 0.06;
    /// The collar's tilt: its front this much higher and its back this
    /// much lower than its centre (a helmet's rim clears the back of the
    /// collar with the head extended in the aero position).
    pub const COLLAR_TILT: f32 = 0.01;
    /// How much of the build's torso girth the neck follows (a heavier
    /// build a thicker neck, a thin one a slimmer one).
    pub const GIRTH_SHARE: f32 = 0.3;
}

/// The head's joint under the skull (the atlas), from the neck's joint.
pub const HEAD_JOINT: [f32; 3] = [0.0, 0.08, 0.012];

/// The neck's joint (its base; rest-pose model coordinates).
pub fn neck_pivot() -> Vec3 {
    v(body::TORSO_PIVOT) + Vec3::Y * body::TORSO
}

/// The neck (skin, on the neck's node): one smooth loft of oval rings from
/// inside the jersey's collar up into the skull, closed at the top. Before
/// (bug 2026-11-28) it was an open tube on the head from 5 cm under the
/// head's one pivot: lifted with the head against the leaning torso its
/// front came out of the jersey and left a gap under the throat.
pub(crate) fn neck_skin(s: &mut Shape, detail: Detail) {
    let first = s.positions.len();
    let j = neck_pivot();
    let rings: Vec<Ring> = neck::RINGS
        .iter()
        .map(|[y, z, hw, hd]| Ring {
            centre: j + Vec3::new(0.0, *y, *z),
            u: Vec3::X * *hw,
            v: Vec3::NEG_Z * *hd,
        })
        .collect();
    let top = neck::RINGS[neck::RINGS.len() - 1];
    s.loft(
        &rings,
        neck_sides(detail),
        false,
        Cap::Open,
        Cap::Point(j + Vec3::new(0.0, neck::TOP, top[1])),
    );
    if detail == Detail::High {
        // Indirect light reaches the sides of the neck more easily than
        // the hollow above the collar and the throat under the jaw.
        for point in &s.positions[first..] {
            let q = *point - j;
            let under = (q.y / 0.065).clamp(0.0, 1.0);
            let throat = ((0.042 - q.z) / 0.080).clamp(0.0, 1.0);
            let collar = ((0.020 - q.y) / 0.045).clamp(0.0, 1.0);
            let light = 1.0 - (0.10 + 0.30 * throat) * under - 0.20 * collar;
            s.colors.push([light, light, light, 1.0]);
        }
    }
}

/// The neck's sides (rounder than a limb: the throat is seen up close).
pub fn neck_sides(detail: Detail) -> u32 {
    match detail {
        Detail::High => 12,
        Detail::Low => 6,
    }
}

/// The jaw with the chin [`face::JAW`] (skin, near model).
fn jaw_skin(s: &mut Shape, skull: Vec3) {
    let (c, r, tilt) = face::JAW;
    let rot = Quat::from_rotation_x(tilt);
    s.ellipsoid(skull + Vec3::from(c), Vec3::from(r), rot, 4, 8);
}

/// The older riders' softer jaw [`face::SOFTER_JAW`] (skin, near model).
fn softer_jaw_skin(s: &mut Shape, skull: Vec3) {
    let (c, r) = face::SOFTER_JAW;
    for k in [-1.0f32, 1.0] {
        let at = skull + Vec3::new(k * c[0], c[1], c[2]);
        s.ellipsoid(at, Vec3::from(r), Quat::IDENTITY, 3, 6);
    }
}

/// The skin the facial hair lies on, as drawn (rest-pose model
/// coordinates): the skull and the neck, on the near model the jaw and,
/// with `softer`, the older riders' softer jaw too.
struct Skin(Vec<[Vec3; 3]>);

impl Skin {
    fn new(skull: Vec3, detail: Detail, softer: bool) -> Self {
        let mut s = Shape::default();
        skull_skin(&mut s, skull, detail);
        neck_skin(&mut s, detail);
        if detail == Detail::High {
            jaw_skin(&mut s, skull);
            if softer {
                softer_jaw_skin(&mut s, skull);
            }
        }
        Self(s.tris().collect())
    }

    /// How far the ray from `o` (inside the head) along the unit vector
    /// `d` reaches to the skin's outer surface.
    fn reach(&self, o: Vec3, d: Vec3) -> f32 {
        ray_last_hit(o, d, &self.0).unwrap_or(0.0)
    }
}

/// The chin-strap beard (bug 2026-11-26, 4N *Fixed (v6.40)*): the band's
/// radius and how far its centre line lies out of the skin (m) – it lies
/// on the jaw line, more than half of it in the skin.
pub const CHIN_STRAP: (f32, f32) = (0.005, 0.002);

/// The chin-strap beard's centre line (rest-pose model coordinates): from
/// under one ear along the lower jaw and under the chin to under the
/// other, every point on the skin as drawn for `detail` (the skull, on
/// the near model the jaw) plus [`CHIN_STRAP`]'s offset, found along a
/// ray from inside the head (bug 2026-11-26: the old arc was a fixed
/// curve 7 – 8 mm out of the near jaw, 1 – 2 cm out of the far head,
/// and floated in front of the jaw).
pub fn chin_strap_path(detail: Detail) -> Vec<Vec3> {
    let skull = skull_centre();
    let skin = Skin::new(skull, detail, false);
    let o = skull + Vec3::new(0.0, -0.05, -0.015);
    let k = if detail == Detail::High { 11 } else { 7 };
    (0..k)
        .map(|i| {
            let a = (i as f32 / (k - 1) as f32 * 2.0 - 1.0) * 85f32.to_radians();
            let aim = skull
                + Vec3::new(
                    0.075 * a.sin(),
                    -0.025 - 0.072 * a.cos(),
                    -0.07 * a.cos() - 0.008,
                );
            let d = (aim - o).normalize();
            o + d * (skin.reach(o, d) + CHIN_STRAP.1)
        })
        .collect()
}

/// The sleeve's radius at the shoulder joint and at its hem (m).
const SLEEVE_RADII: (f32, f32) = (0.0515, 0.047);

/// A joint's profile, starting at its crown (height
/// above the joint, radius) and the top's height, in shares of the radius.
type Ball = (&'static [(f32, f32)], f32);
/// Rounded deltoid: the fullest section sits below the joint, and the
/// cloth tapers towards the sleeve. The far silhouette keeps its blunt cap.
const SHOULDER_BALL: Ball = (&[(0.72, 0.55), (0.09, 0.99), (-1.12, 1.055)], 0.90);
const SHOULDER_BALL_FAR: Ball = (&[(0.25, 0.97)], 0.9);
/// The elbow's (near; its lower half would be hidden in the forearm).
const ELBOW_BALL: Ball = (&[(0.707, 0.707), (0.0, 1.0)], 1.0);
/// A soft elbow, the bulge of the upper forearm and its taper into
/// the wrist. The cuff follows the exact same profile.
const FOREARM_PROFILE: Ball = (
    &[
        (0.707, 0.707),
        (0.0, 1.0),
        (
            (glove::BULGE - body::FOREARM) / glove::ELBOW,
            glove::BULGE_R / glove::ELBOW,
        ),
        (
            (glove::TAPER - body::FOREARM) / glove::ELBOW,
            glove::TAPER_R / glove::ELBOW,
        ),
    ],
    1.0,
);

/// A cycling shoe in the near model. Follow the heel, instep, ball and
/// toe box. The two bottom edges form a flat, darker sole at the cleat.
/// All three finishes share the same last. The rain cover adds thickness.
fn cycling_shoe(shape: &mut Shape, ankle: Vec3, cover: f32, toe: f32) {
    // Along the foot (−z), half width, height and lift of the toe.
    let rows = [
        (0.044 + cover, 0.036, 0.083, 0.0),
        (-0.025, 0.044, 0.086, 0.0),
        (-0.132, 0.049, 0.052, 0.0),
        (-0.189, 0.039 - toe, 0.038, 0.005),
    ];
    let bottom = ankle + Vec3::Y * (body::CLEAT[1] - cover);
    let mut points = Vec::new();
    let mut tris = Vec::new();
    let mut light = Vec::new();
    const N: u32 = 8;
    for (z, w, h, lift) in rows {
        let w = w + cover;
        let h = h + 2.0 * cover;
        // Rubber sole, edge of the upper and the curve over the foot.
        for (x, y, value) in [
            (0.95, 0.011, 0.16),
            (0.81, 0.0, 0.09),
            (-0.81, 0.0, 0.09),
            (-0.95, 0.011, 0.16),
            (-1.0, 0.018, 0.92),
            (-0.57, h, 1.0),
            (0.57, h, 1.0),
            (1.0, 0.018, 0.92),
        ] {
            points.push(bottom + Vec3::new(x * w, lift + y, z));
            light.push(value);
        }
    }
    let heel = points.len() as u32;
    points.push(bottom + Vec3::new(0.0, 0.037, 0.055 + cover));
    points.push(bottom + Vec3::new(0.0, 0.021, -0.215 - cover - toe));
    light.extend([0.72, 0.65]);
    for i in 0..N {
        let j = (i + 1) % N;
        for row in 0..3 {
            let (a, b) = (row * N + i, row * N + j);
            tris.extend([[a, b, a + N], [b, b + N, a + N]]);
        }
        tris.extend([[heel, j, i], [heel + 1, 3 * N + i, 3 * N + j]]);
    }
    let start = shape.positions.len();
    shape.add_smooth(&points, &tris);
    shape.colour_from(start, |i| [light[i], light[i], light[i], 1.0]);
}

/// Close the calf over the knee in the same loft. The old full sphere
/// duplicated an entire hemisphere inside the shin. The shared rim also
/// avoids the crease where that sphere cut through the skin or tights.
fn shin_shell(shape: &mut Shape, calf: &[Ring], radius: f32, detail: Detail) {
    let n = detail.sides();
    if detail == Detail::Low {
        shape.loft(calf, n, false, Cap::Open, Cap::Open);
        return;
    }
    let knee = calf[0];
    let mut rim = knee.scaled(0.75);
    rim.centre += Vec3::Y * (0.707 * radius);
    // The leg narrows directly below the kneecap, then fills
    // out towards the back of the calf. Leave the sock rings alone.
    let mut hollow = knee.lerp(&calf[1], 0.38).scaled(0.885);
    hollow.centre.z -= 0.002;
    let mut rings = vec![rim, knee, hollow];
    rings.extend_from_slice(&calf[1..]);
    let top = Cap::Point(knee.centre + Vec3::Y * radius);
    shape.loft(&rings, n, false, top, Cap::Open);
}

/// A limb's tube (of `n` sides) from its `joint` down to `end`, closed over the joint by a
/// ball round it (radii at the joint and at the end). A ball round the
/// joint looks the same however the limb turns, so nothing comes out of the
/// outline when it does. The sleeve was a tube cut open 2 cm above the
/// shoulder joint, whose rim stuck out beside the shoulder's cap as a sharp
/// tooth in every pose (bug 2026-12-25).
fn limb_with_ball(shape: &mut Shape, joint: Vec3, end: Vec3, r: (f32, f32), ball: Ball, n: u32) {
    let (rings, top) = ball;
    let mut rings: Vec<Ring> = rings
        .iter()
        .map(|(y, k)| Ring::circle(joint + Vec3::Y * r.0 * y, Vec3::NEG_Y, r.0 * k))
        .collect();
    rings.push(Ring::circle(end, Vec3::NEG_Y, r.1));
    let top = Cap::Point(joint + Vec3::Y * r.0 * top);
    shape.loft(&rings, n, false, top, Cap::Open);
}

/// The jersey's torso shell (spec §2.6): rings from the hem to the
/// shoulders as (height above the torso's pivot, half width, half depth,
/// z offset from the pivot, the ring's tilt), m. The hem hangs over the
/// hips (bug 2026-11-16: the old hem was narrower than the bib under it)
/// and is cut higher at the front than at the back (a dropped tail: the
/// tilt, the hem's back this much lower and its front this much higher
/// than its centre), so the bib stays under the jersey when the rider
/// folds forward (`crate::clothing` checks it).
pub const JERSEY_SHELL: [[f32; 5]; 5] = [
    [-0.055, 0.16, 0.106, -0.008, 0.02],
    [0.03, 0.162, 0.106, -0.007, 0.0],
    [0.14, 0.16, 0.1, -0.005, 0.0],
    [0.3, 0.18, 0.115, 0.005, 0.0],
    [0.42, 0.19, 0.105, 0.01, 0.0],
];

/// [`JERSEY_SHELL`] as loft rings (rest-pose model coordinates), each
/// pushed `off` outwards (0: the jersey itself).
pub fn jersey_rings_out(off: f32) -> Vec<Ring> {
    let pivot = v(body::TORSO_PIVOT);
    JERSEY_SHELL
        .iter()
        .map(|[y, hw, hd, z, tilt]| Ring {
            centre: Vec3::new(0.0, pivot.y + y, pivot.z + z),
            u: Vec3::X * (hw + off),
            v: Vec3::new(0.0, *tilt, -(hd + off)),
        })
        .collect()
}

/// [`JERSEY_SHELL`] as loft rings (rest-pose model coordinates).
pub fn jersey_rings() -> Vec<Ring> {
    jersey_rings_out(0.0)
}

/// The sides of the jersey's shell (the far one ten, not eight: the
/// bib's six sides need the rounder outline inside it).
pub fn jersey_sides(detail: Detail) -> u32 {
    match detail {
        Detail::High => detail.sides() + 4,
        Detail::Low => detail.sides() + 6,
    }
}

/// The rows of the near jersey's shell over the chest between its rings
/// (m above the torso's pivot; 4S F2 *The chest*): on the straight edges
/// between the rings, so body A's shell is the same, and the chest of the
/// feminine bodies ([`crate::figure::warp`]) has the loops to be round –
/// 2 cm apart from the fullest point to the top edge, where it bends most.
pub const JERSEY_CHEST_ROWS: [f32; 7] = [0.20, 0.25, 0.28, 0.32, 0.34, 0.36, 0.38];

/// The heights (m above the torso's pivot) of the zip's points: the
/// jersey's rows, so the zip follows the chest's arc.
pub const ZIP_ROWS: [f32; 11] = [
    0.42, 0.38, 0.36, 0.34, 0.32, 0.30, 0.28, 0.25, 0.20, 0.14, 0.05,
];

/// The zip's half width and how far it lies in front of the jersey (m).
pub const ZIP_HALF_WIDTH: f32 = 0.003;
pub const ZIP_OUT: f32 = 0.0015;

/// The jersey's torso shell from the hem to the shoulders' ring as
/// vertices and outward triangles: columns up the body, each with its
/// rows. The far one is the loft of [`JERSEY_SHELL`]; the near one's
/// front from 30° to 150° has four more columns (the middles of the
/// front's edges) and the rows of [`JERSEY_CHEST_ROWS`] too, the strips
/// between a front and a side column joined without gaps. Every added
/// point lies on the faceted shell, so body A's shape is unchanged.
pub fn jersey_body(detail: Detail) -> (Vec<Vec3>, Vec<[u32; 3]>) {
    jersey_mesh(detail, None)
}

// The shoulder panel and the tops of the sleeves overlap the yoke
// so the arm can turn freely. Shade the join like one continuous
// surface. Keep the sleeve normals below the armpit and the original
// chest and collar normals either side of the panel.
fn shoulder_normals(shape: &mut Shape) {
    for (&pos, normal) in shape.positions.iter().zip(&mut shape.normals) {
        let q = pos - v(body::TORSO_PIVOT);
        let x = q.x.abs();
        let coverage =
            ((q.y - 0.396) / 0.046).clamp(0.0, 1.0) * ((x - 0.055) / 0.065).clamp(0.0, 1.0);
        if coverage == 0.0 {
            continue;
        }
        let outer = (x - 0.162).max(0.0);
        let n = Vec3::new(
            q.x.signum() * (0.009 + outer * 0.86),
            (q.y - 0.423).max(0.0),
            q.z * 1.14,
        )
        .normalize_or(*normal);
        *normal = normal.lerp(n, coverage).normalize_or(*normal);
    }
}

fn jersey_collar() -> Ring {
    let [cy, chw, chd, cz] = neck::COLLAR;
    Ring {
        centre: neck_pivot() + Vec3::new(0.0, cy, cz),
        u: Vec3::X * chw,
        v: Vec3::new(0.0, neck::COLLAR_TILT, -chd),
    }
}

fn yoke(s: f32, c: f32) -> Vec3 {
    v(body::TORSO_PIVOT) + Vec3::new(0.157 * c, 0.455 + 0.012 * c * c, 0.011 - 0.089 * s)
}

fn jersey_mesh(detail: Detail, collar: Option<Ring>) -> (Vec<Vec3>, Vec<[u32; 3]>) {
    let sides = jersey_sides(detail);
    let rings = jersey_rings();
    let pivot = v(body::TORSO_PIVOT);
    let n = sides as f32;
    let corner = |k: u32, h: f32, ring: Option<usize>| -> Vec3 {
        let k = k % sides;
        match ring {
            Some(i) => {
                let a = k as f32 / n * std::f32::consts::TAU;
                let r = &rings[i];
                r.centre + r.u * a.cos() + r.v * a.sin()
            }
            None => shell_corner(sides, k, pivot.y + h, 0.0).expect("below the shoulders"),
        }
    };
    let coarse: Vec<(f32, Option<usize>)> = JERSEY_SHELL
        .iter()
        .enumerate()
        .map(|(i, r)| (r[0], Some(i)))
        .collect();
    let mut fine = coarse.clone();
    fine.extend(JERSEY_CHEST_ROWS.iter().map(|h| (*h, None)));
    fine.sort_by(|a, b| a.0.total_cmp(&b.0));
    // The columns: (corner, half step to the next corner?, rows).
    let near = detail == Detail::High;
    let in_front = |t: f32| near && (1.0 / 12.0 - 1e-4..=5.0 / 12.0 + 1e-4).contains(&t);
    let split_edge = |k: u32| in_front(k as f32 / n) && in_front((k + 1) as f32 / n);
    let mut columns: Vec<Vec<(f32, Vec3)>> = Vec::new();
    for k in 0..sides {
        let t = k as f32 / n;
        let rows = if in_front(t) { &fine } else { &coarse };
        columns.push(rows.iter().map(|(h, r)| (*h, corner(k, *h, *r))).collect());
        if split_edge(k) {
            columns.push(
                fine.iter()
                    .map(|(h, r)| (*h, (corner(k, *h, *r) + corner(k + 1, *h, *r)) * 0.5))
                    .collect(),
            );
        }
    }
    let mut verts = Vec::new();
    let mut starts = Vec::new();
    for c in &columns {
        starts.push(verts.len() as u32);
        verts.extend(c.iter().map(|(_, p)| *p));
    }
    let mut tris = Vec::new();
    let count = columns.len();
    for j in 0..count {
        let (l, r) = (&columns[j], &columns[(j + 1) % count]);
        let (sl, sr) = (starts[j], starts[(j + 1) % count]);
        let (mut i, mut k) = (0usize, 0usize);
        while i + 1 < l.len() || k + 1 < r.len() {
            let left = k + 1 >= r.len() || (i + 1 < l.len() && l[i + 1].0 <= r[k + 1].0);
            if left {
                tris.push([sl + i as u32, sr + k as u32, sl + i as u32 + 1]);
                i += 1;
            } else {
                tris.push([sl + i as u32, sr + k as u32, sr + k as u32 + 1]);
                k += 1;
            }
        }
    }
    if let Some(collar) = collar {
        // One continuous surface, including the shoulders. Raise the
        // trapezius on each side of the neck, leaving the centre line
        // clear for the zip and the back of a tilted helmet.
        let shoulder = verts.len() as u32;
        for k in 0..sides {
            let (s, c) = (k as f32 / n * std::f32::consts::TAU).sin_cos();
            verts.push(yoke(s, c));
        }
        let rim = verts.len() as u32;
        for k in 0..sides {
            let (s, c) = (k as f32 / n * std::f32::consts::TAU).sin_cos();
            verts.push(collar.centre + collar.u * c + collar.v * s + Vec3::Y * (0.026 * c * c));
        }
        let dip = verts.len() as u32;
        verts.push(collar.centre - Vec3::Y * (neck::COLLAR_DIP + neck::COLLAR[0]));
        // Join the extra columns at the chest into the regular ring.
        // Reusing the last vertex of each column shares its normal too.
        let top = |j: usize| starts[j % count] + columns[j % count].len() as u32 - 1;
        let mut j = 0;
        for k in 0..sides {
            let next = (k + 1) % sides;
            let (a, b) = (shoulder + k, shoulder + next);
            let (c, d) = (rim + k, rim + next);
            tris.push([top(j), top(j + 1), a]);
            j += 1;
            if split_edge(k) {
                tris.push([top(j), top(j + 1), b]);
                tris.push([top(j), b, a]);
                j += 1;
            } else {
                tris.push([top(j), b, a]);
            }
            tris.extend([[a, b, c], [b, d, c], [c, d, dip]]);
        }
        debug_assert_eq!(j, count);
    }
    (verts, tris)
}

/// Corner `k` (of `sides`, at angle `k / sides · 2π`: 0 the rider's
/// right, a quarter turn the front, three quarters the back) of the
/// jersey's faceted shell pushed `off` outwards, at height `y`: on the
/// straight edge between the rings the loft draws, continued straight
/// below the hem. `None` above the shoulders.
pub fn shell_corner(sides: u32, k: u32, y: f32, off: f32) -> Option<Vec3> {
    let rings = jersey_rings_out(off);
    let a = k as f32 / sides as f32 * std::f32::consts::TAU;
    let pts: Vec<Vec3> = rings
        .iter()
        .map(|r| r.centre + r.u * a.cos() + r.v * a.sin())
        .collect();
    if y > pts[pts.len() - 1].y {
        return None;
    }
    let i = pts
        .windows(2)
        .position(|w| y <= w[1].y)
        .unwrap_or(pts.len() - 2);
    let (p, q) = (pts[i], pts[i + 1]);
    Some(p + (q - p) * ((y - p.y) / (q.y - p.y)))
}

/// Whether `p` (rest-pose model coordinates, the torso's frame) is above
/// the jersey's hem, and how far (m, negative below; measured
/// vertically).
pub fn above_hem(p: Vec3) -> f32 {
    let hem = jersey_rings()[0];
    let n = hem.u.cross(hem.v).normalize();
    let n = if n.y < 0.0 { -n } else { n };
    (p - hem.centre).dot(n) / n.y
}

/// The node of the jersey's back pockets (on the torso; spec §2.6): an
/// optional node, shown with every jersey but the skinsuit.
pub const POCKETS: &str = "jersey_pockets";
/// The pockets' top band in the kit pattern's colour, shown when the
/// jersey designer has a second colour (spec §14 Phase 8 T6).
pub const POCKET_BAND: &str = "jersey_pockets_band";
/// The anchors at the openings of the left, centre and right pocket
/// (model contract, spec §14 Phase 15, 15B): children of the torso, the
/// origin in the opening, +z out of the back, +y up along it. The phone
/// of the status signs is taken from `anchor_pocket_c` (spec §2.6).
pub const POCKET_ANCHORS: [&str; 3] = ["anchor_pocket_l", "anchor_pocket_c", "anchor_pocket_r"];

/// The back pockets' measures (spec §2.6, reference: three open pockets
/// side by side across the lower back, the opening 12–15 cm above the
/// hem, an elastic band at the top, the same fabric as the jersey).
pub mod pocket {
    /// The panel's bottom above the hem where it is highest under the
    /// panel (its sides), the opening (its top) above the hem's lowest
    /// point (the middle of the back), m: the pockets sit level.
    pub const BOTTOM: f32 = 0.012;
    pub const TOP: f32 = 0.14;
    /// The elastic band at the top (m).
    pub const BAND: f32 = 0.018;
    /// The panel reaches this far round the body each side of the
    /// spine (rad; ~55°: most of the back's width).
    pub const HALF_ANGLE: f32 = 0.96;
    /// The panel's distance outside the jersey's shell: at the seams
    /// between the pockets (a crease), on a pocket, at its bulge (half way
    /// down: something inside), on the band and its top lip (m).
    pub const SEAM: f32 = 0.0026;
    pub const FLAT: f32 = 0.007;
    pub const BULGE: f32 = 0.013;
    pub const BAND_OUT: f32 = 0.009;
    pub const LIP: f32 = 0.0026;
}

/// The point of the jersey's faceted shell (the loft of [`jersey_rings`]
/// with `sides` corners) at height `y` and angle `theta` (0 = the
/// rider's right, 3π/2 = the middle of the back), pushed `off` outwards:
/// on the shell's facets, so a surface through such points runs parallel
/// to the jersey.
pub fn shell_point(sides: u32, y: f32, theta: f32, off: f32) -> Vec3 {
    let step = std::f32::consts::TAU / sides as f32;
    let th = theta.rem_euclid(std::f32::consts::TAU);
    let k = (th / step).floor();
    let f = th / step - k;
    let corner = |k: u32| shell_corner(sides, k % sides, y, off).expect("below the shoulders");
    corner(k as u32).lerp(corner(k as u32 + 1), f)
}

/// The back pockets' panel on the torso and the top band in the
/// pattern colour (rest-pose model coordinates), and the anchors at the
/// three openings: (position, outward direction).
fn pockets(detail: Detail) -> (Parts, Parts, [(Vec3, Vec3); 3]) {
    use pocket::*;
    use std::f32::consts::PI;
    let sides = jersey_sides(detail);
    // The pockets sit level across the back: their bottom above the hem
    // where it is highest under them (at the panel's sides: the hem drops
    // to the back), the opening measured from the hem's lowest point.
    let tilt = JERSEY_SHELL[0][4];
    let centre = jersey_rings()[0].centre.y;
    let hem = centre - tilt;
    let side_hem = centre - tilt * HALF_ANGLE.cos();
    let back = 1.5 * PI;
    // Columns: per pocket its left seam, its middle; the last seam.
    let cols: Vec<(f32, bool)> = (0..=6)
        .map(|c| {
            let theta = back - HALF_ANGLE + 2.0 * HALF_ANGLE * c as f32 / 6.0;
            (theta, c % 2 == 0)
        })
        .collect();
    // Rows: bottom, the bulge, the band's lower edge, the top, the lip.
    let rows = [
        (side_hem + BOTTOM, 0),
        (0.5 * (side_hem + BOTTOM + hem + TOP - BAND), 1),
        (hem + TOP - BAND, 2),
        (hem + TOP, 3),
        (hem + TOP + 0.004, 4),
    ];
    let off = |row: usize, seam: bool| match (row, seam) {
        (4, _) => LIP,
        (2 | 3, _) => BAND_OUT,
        (_, true) => SEAM,
        (1, false) => BULGE,
        _ => FLAT,
    };
    let grid = |rows: &[(f32, usize)], extra: f32| -> (Vec<Vec3>, Vec<[u32; 3]>) {
        let w = cols.len();
        let verts: Vec<Vec3> = rows
            .iter()
            .flat_map(|&(y, r)| {
                cols.iter()
                    .map(move |&(th, seam)| shell_point(sides, y, th, off(r, seam) + extra))
            })
            .collect();
        let mut tris = Vec::new();
        for r in 0..rows.len() - 1 {
            for c in 0..w - 1 {
                let a = (r * w + c) as u32;
                let (b, d, e) = (a + 1, a + w as u32, a + w as u32 + 1);
                // Columns run from the rider's left to the right (−x … +x,
                // left to right seen from behind), rows upwards: outward
                // faces.
                tris.push([a, b, d]);
                tris.push([b, e, d]);
            }
        }
        (verts, tris)
    };
    // The panel with its seams and bulges, the band and its lip: flat
    // shaded, so the seams read as creases.
    let mut panel = Parts::new();
    // (Far away without the 4 mm lip.)
    let shown = match detail {
        Detail::High => &rows[..],
        Detail::Low => &rows[..4],
    };
    let (v, t) = grid(shown, 0.0);
    panel.slot("jersey").add_flat(&v, &t);
    // The band's accent copy just outside it.
    let mut band = Parts::new();
    let (v, t) = grid(&rows[2..4], 0.0012);
    band.slot("accent").add_flat(&v, &t);
    let anchors = [1usize, 3, 5].map(|c| {
        let th = cols[c].0;
        let y = hem + TOP - 0.01;
        let at = shell_point(sides, y, th, 0.5 * FLAT);
        let side = shell_point(sides, y, th + 0.01, 0.5 * FLAT) - at;
        (at, side.cross(Vec3::Y).normalize())
    });
    (panel, band, anchors)
}

/// The 4N hair catalogue, the moustaches and beards, and the age's face
/// (spec §14 Phase 4, 4N N3, N5, N6) on the head, round the skull's
/// centre `skull`: own work, generated (licence rule 8A). Every hair
/// shape stays inside each helmet's shell or leaves below its rim at the
/// back; the facial hair lies on the face under the straps
/// (`crate::helmet` checks both).
fn hair_and_face(m: &mut Model, head: usize, skull: Vec3, detail: Detail) {
    let hi = detail == Detail::High;
    let n = detail.sides();
    // Moustaches (4N N6), in the facial hair's colour.
    let lip = skull + Vec3::new(0.0, -0.038, -0.094);
    let tash = |p: &mut Parts, r: Vec3| {
        p.slot("facial_hair")
            .ellipsoid(lip, r, Quat::IDENTITY, 3, if hi { 6 } else { 4 })
    };
    opt_node(m, opt::MOUSTACHE[0], head, |p| {
        tash(p, Vec3::new(0.028, 0.008, 0.012))
    });
    opt_node(m, opt::MOUSTACHE[1], head, |p| {
        tash(p, Vec3::new(0.032, 0.011, 0.014))
    });
    opt_node(m, opt::MOUSTACHE[2], head, |p| {
        tash(p, Vec3::new(0.027, 0.0075, 0.012));
        for s in [-1.0f32, 1.0] {
            p.slot("facial_hair").ellipsoid(
                lip + Vec3::new(s * 0.033, 0.006, 0.008),
                Vec3::new(0.012, 0.004, 0.006),
                Quat::from_rotation_z(s * 0.8),
                3,
                4,
            );
        }
    });
    opt_node(m, opt::MOUSTACHE[3], head, |p| {
        tash(p, Vec3::new(0.03, 0.009, 0.012));
        for s in [-1.0f32, 1.0] {
            p.slot("facial_hair").ellipsoid(
                lip + Vec3::new(s * 0.027, -0.022, 0.008),
                Vec3::new(0.006, 0.022, 0.009),
                Quat::IDENTITY,
                3,
                4,
            );
        }
    });
    opt_node(m, opt::MOUSTACHE[4], head, |p| {
        tash(p, Vec3::new(0.025, 0.0035, 0.0105))
    });
    // Beards.
    let chin = |p: &mut Parts, c: Vec3, r: Vec3, tilt: f32| {
        p.slot("facial_hair").ellipsoid(
            skull + c,
            r,
            Quat::from_rotation_x(tilt),
            if hi { 4 } else { 3 },
            n,
        )
    };
    // The stubble and the short stubble beard: on the near model on the
    // skin, the mouth free (bug 2026-11-26); the far head has no lips.
    for (k, c, r) in [
        (0, [0.0, -0.056, -0.024], [0.066, 0.042, 0.064]),
        (1, [0.0, -0.057, -0.029], [0.0665, 0.043, 0.066]),
    ] {
        let (c, r) = (Vec3::from(c), Vec3::from(r));
        opt_node(m, opt::BEARD[k], head, |p| chin(p, c, r, 0.15));
    }
    opt_node(m, opt::BEARD[2], head, |p| {
        chin(
            p,
            Vec3::new(0.0, -0.058, -0.038),
            Vec3::new(0.067, 0.043, 0.064),
            0.15,
        )
    });
    opt_node(m, opt::BEARD[3], head, |p| {
        chin(
            p,
            Vec3::new(0.0, -0.058, -0.043),
            Vec3::new(0.066, 0.043, 0.062),
            0.15,
        )
    });
    opt_node(m, opt::BEARD[4], head, |p| {
        chin(
            p,
            Vec3::new(0.0, -0.08, -0.068),
            Vec3::new(0.021, 0.017, 0.011),
            0.3,
        )
    });
    opt_node(m, opt::BEARD[5], head, |p| {
        // On the jaw line from ear to ear (bug 2026-11-26).
        let path = chin_strap_path(detail);
        let radii = vec![CHIN_STRAP.0; path.len()];
        p.slot("facial_hair")
            .sweep(&path, &radii, if hi { 4 } else { 3 }, true);
    });
    opt_node(m, opt::BEARD[6], head, |p| {
        chin(
            p,
            Vec3::new(0.0, -0.058, -0.043),
            Vec3::new(0.066, 0.043, 0.062),
            0.15,
        );
        chin(
            p,
            Vec3::new(0.0, -0.1, -0.072),
            Vec3::new(0.04, 0.035, 0.028),
            0.15,
        );
    });
    // The age's lines and the softer jaw (4N N3, Q12): near model only –
    // under each face shape's node, on its sculpted face
    // ([`opt_node_face`]); the far model's nodes are empty.
    if !hi {
        opt_node(m, opt::FACE_LINES[0], head, |_| {});
        opt_node(m, opt::FACE_LINES[1], head, |_| {});
        opt_node(m, opt::FACE_JAW, head, |_| {});
    }
    // The near model's facial hair lies on the sculpted face (4N *Faces*,
    // `crate::faces`): the shapes above are the far model's. Every face
    // shape has its own (4N Q35 (b)): Classic's in the nodes above, the
    // others' in nodes of their own on the head.
    // Each with the face's female end as its morph target (4S F3), so
    // it fits the face at every place of the slider.
    if hi {
        let (set, target) = (crate::faces::set(), crate::faces::target(0));
        let mut put = |name: &str, parts: &Parts, to: &Parts| {
            let i = m.node(name).expect("an optional node");
            m.nodes[i].primitives.clear();
            parts.clone().attach_morph(to, m, i);
        };
        for (k, name) in opt::MOUSTACHE.iter().enumerate() {
            put(name, &set.moustaches[k], &target.moustaches[k]);
        }
        for (k, name) in opt::BEARD.iter().enumerate() {
            put(name, &set.beards[k], &target.beards[k]);
        }
        for shape in 1..crate::faces::SHAPES {
            let (set, target, names) = (
                crate::faces::set_of(shape),
                crate::faces::target(shape),
                face_nodes(shape as u8),
            );
            for (k, name) in names.moustaches.iter().enumerate() {
                morph_node(m, name, head, &set.moustaches[k], &target.moustaches[k]);
            }
            for (k, name) in names.beards.iter().enumerate() {
                morph_node(m, name, head, &set.beards[k], &target.beards[k]);
            }
        }
    }
}

/// The near model's nodes of face shape `k` (4N Q35 (b); an index into
/// `ocw_core::character::FACES`): Classic's are the names of before
/// ([`FACE`], [`LIPS`], [`LIP_LOWER`], [`opt::FACE_LINES`],
/// [`opt::FACE_JAW`], [`opt::BEARD`], [`opt::MOUSTACHE`]), the others' the
/// same with `_<id>` after them (`face_features_round`,
/// `beard_full_round`). The face's node holds its lips, its blink lids
/// (4N Q33), its lines and its softer jaw; the facial hair hangs from
/// the head.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FaceNodes {
    pub features: &'static str,
    pub lips: &'static str,
    pub lip_lower: &'static str,
    /// The blink lids: the left eye's, the right eye's.
    pub lids: [&'static str; 2],
    pub lines: [&'static str; 2],
    pub jaw: &'static str,
    pub beards: [&'static str; 7],
    pub moustaches: [&'static str; 5],
    /// The eyeliner (4S F3; under the face's node, shown when worn).
    pub liner: &'static str,
}

/// The Classic face's eyeliner node (4S F3).
pub const LINER: &str = "face_liner";

/// The Classic face's blink lids (4N Q33 (b)).
pub const LIDS: [&str; 2] = ["face_lid_l", "face_lid_r"];

/// The nodes of face shape `k` (past the list: Classic's).
pub fn face_nodes(k: u8) -> &'static FaceNodes {
    static ALL: std::sync::OnceLock<Vec<FaceNodes>> = std::sync::OnceLock::new();
    let all = ALL.get_or_init(|| {
        (0..crate::faces::SHAPES)
            .map(|k| {
                if k == 0 {
                    return FaceNodes {
                        features: FACE,
                        lips: LIPS,
                        lip_lower: LIP_LOWER,
                        lids: LIDS,
                        lines: opt::FACE_LINES,
                        jaw: opt::FACE_JAW,
                        beards: opt::BEARD,
                        moustaches: opt::MOUSTACHE,
                        liner: LINER,
                    };
                }
                let id = crate::faces::CASTS[k].id;
                let named =
                    |n: &str| -> &'static str { Box::leak(format!("{n}_{id}").into_boxed_str()) };
                FaceNodes {
                    features: named(FACE),
                    lips: named(LIPS),
                    lip_lower: named(LIP_LOWER),
                    lids: LIDS.map(named),
                    lines: opt::FACE_LINES.map(named),
                    jaw: named(opt::FACE_JAW),
                    beards: opt::BEARD.map(named),
                    moustaches: opt::MOUSTACHE.map(named),
                    liner: named(LINER),
                }
            })
            .collect()
    });
    all.get(k as usize).unwrap_or(&all[0])
}

/// Every face shape's nodes, Classic's first.
pub fn all_face_nodes() -> impl Iterator<Item = &'static FaceNodes> {
    (0..crate::faces::SHAPES as u8).map(face_nodes)
}

/// The face's node [`FACE`] on the head (4N *Faces*, `crate::faces`;
/// the far model's is empty) and, on the near model, one node per face
/// shape (4N Q35 (b), [`face_nodes`]; one is shown, [`visible`]): the
/// sculpted skin with the eyes, lids, brows, ears and nostrils, and under
/// it the lips – the upper lip and the mouth's inside at the mouth's
/// centre, the lower lip in its own node, which the renderer drops while
/// the rider speaks (Phase 4 Q24) –, the blink lids (Q33 (b): turned up
/// into the head about the eye's centre at rest, [`blink_lid_rotation`];
/// the renderer turns them down for a blink), the age's lines and the
/// softer jaw.
fn opt_node_face(m: &mut Model, head: usize, detail: Detail) {
    if detail != Detail::High {
        let f = m.add(Node::new(FACE, Some(head), Vec3::ZERO));
        // (The eyeliner's node, empty: 4S F3.)
        m.add(Node::new(LINER, Some(f), Vec3::ZERO));
        return;
    }
    // Every part with the face's female end as its morph target (4S F3:
    // the female-to-male slider; the male end is the face as before).
    for k in 0..crate::faces::SHAPES {
        let (set, to, names) = (
            crate::faces::set_of(k),
            crate::faces::target(k),
            face_nodes(k as u8),
        );
        let i = m.add(Node::new(names.features, Some(head), Vec3::ZERO));
        set.face.clone().attach_morph(&to.face, m, i);
        let local = m
            .world(i)
            .inverse()
            .transform_point3(crate::faces::mouth_of(k));
        let lips = m.add(Node::new(names.lips, Some(i), local));
        let lower = m.add(Node::new(names.lip_lower, Some(lips), Vec3::ZERO));
        set.lips.0.clone().attach_morph(&to.lips.0, m, lips);
        set.lips.1.clone().attach_morph(&to.lips.1, m, lower);
        for side in 0..2 {
            let at = m
                .world(i)
                .inverse()
                .transform_point3(crate::faces::eye_centre(side));
            let lid = m.add(Node::new(names.lids[side], Some(i), at));
            set.lids[side].clone().attach_morph(&to.lids[side], m, lid);
            m.nodes[lid].rotation = blink_lid_rotation(0.0);
        }
        for (k, name) in names.lines.iter().enumerate() {
            morph_node(m, name, i, &set.lines[k], &to.lines[k]);
        }
        morph_node(m, names.jaw, i, &set.soft_jaw, &to.soft_jaw);
        morph_node(m, names.liner, i, &set.liner, &to.liner);
    }
}

/// The blink lid's turn in its node for an eye closed by `closed` (0
/// open: turned up into the head by `crate::faces::LID_OPEN`; 1 closed:
/// as built) – 4N Q33 (b).
pub fn blink_lid_rotation(closed: f32) -> Quat {
    use crate::faces::{BLINK_R, LID_OPEN, at};
    // The opening spans about 0.46 rad. The rest of the turn tucks
    // the lid under the fold. At half closure only 1/256 of that
    // extra turn remains, so the lid is crossing the iris.
    const ARC: f32 = (at::LID_UP + at::LID_DOWN) / BLINK_R;
    let open = 1.0 - closed.clamp(0.0, 1.0);
    Quat::from_rotation_x(ARC * open + (LID_OPEN - ARC) * open.powi(8))
}

/// Builds the rider model.
pub fn build(detail: Detail) -> Model {
    use body::{HIP_HALF_WIDTH, SHOULDER_HALF_WIDTH, SHOULDER_HEIGHT, TORSO_PIVOT};
    let mut m = Model::default();
    let n = detail.sides();
    let hi = detail == Detail::High;
    let root = m.add(Node::new("rider", None, Vec3::ZERO));
    let pelvis = m.add(Node::new(PELVIS, Some(root), Vec3::ZERO));
    // Hips and seat: shorts.
    let mut p = Parts::new();
    let ring = |y: f32, hw: f32, hd: f32, z: f32| Ring {
        centre: Vec3::new(0.0, y, z),
        u: Vec3::X * hw,
        v: Vec3::NEG_Z * hd,
    };
    // The bib's seat: widest over the hips under the jersey's hem, then
    // narrower up to the hip joint's height, closed there just above the
    // hem (spec §2.6; bug
    // 2026-11-16: the old waist was as wide as the jersey and reached 9 cm
    // above its hem, showing through it; `crate::clothing` checks the
    // layers).
    let seat = |p: &mut Parts, slot: &'static str, k: f32| {
        let rings: Vec<Ring> = SEAT
            .iter()
            .map(|[y, hw, hd, z]| ring(*y, hw + k, hd + k, *z))
            .collect();
        p.slot(slot).loft(
            &rings,
            seat_sides(detail),
            false,
            Cap::Point(Vec3::new(0.0, SEAT_BOTTOM - k, 0.0)),
            Cap::Flat,
        );
    };
    seat(&mut p, "shorts", 0.0);
    p.attach(&mut m, pelvis);
    // The race number's paper plates on the hips (in the shorts' slot: the
    // gear shader draws the paper and the digits).
    for (s, name) in opt::HIP_NUMBER.iter().enumerate() {
        let sign = if s == 0 { -1.0 } else { 1.0 };
        let (outer, half_t, [cy, cz], [hy, hz]) = HIP_PLATE;
        opt_node(&mut m, name, pelvis, |p| {
            p.slot("shorts").cuboid(
                Vec3::new(sign * (outer - half_t), cy, cz),
                Vec3::new(half_t, hy, hz),
                Quat::IDENTITY,
            );
        });
    }
    // The skinsuit over the shorts.
    opt_node(&mut m, opt::SUIT_PELVIS, pelvis, |p| {
        seat(p, "jersey", SUIT_SEAT)
    });
    // Legs.
    for s in 0..2 {
        let x = if s == 0 {
            -HIP_HALF_WIDTH
        } else {
            HIP_HALF_WIDTH
        };
        let hip = Vec3::new(x, 0.0, 0.0);
        let thigh = m.add(Node::new(THIGH[s], Some(pelvis), hip));
        let mut p = Parts::new();
        let knee = hip - Vec3::Y * body::THIGH;
        let shorts_end = hip - Vec3::Y * 0.3;
        let short_leg = |p: &mut Parts, slot: &'static str, k: f32| {
            // The thigh's top is closed and rounded about the hip joint
            // ([`THIGH_TOP`]; bug 2026-11-19: the leg began as an open
            // tube 6 cm under the joint, which a bent hip swung out of
            // the seat – a cut-off thigh beside the seat seen from
            // behind). Narrow over the joint, so it stays inside the
            // jersey standing (the old leg began 3 cm above the joint
            // at full width, out through the jersey's sides).
            let rings: Vec<Ring> = THIGH_TOP
                .iter()
                .map(|[y, r]| (*y, *r))
                .chain([(-0.14, 0.07), (shorts_end.y - hip.y, 0.06)])
                .map(|(y, r)| {
                    let mut ring = Ring::circle(hip + Vec3::Y * y, Vec3::NEG_Y, r + k);
                    if hi && (y == -0.14 || y == THIGH_TOP[1][0]) {
                        // Pitch the upper ring down towards the back to
                        // carry the seat into the legs. Keep the front high
                        // under the jersey and the widest point inside the
                        // hip plate. Both layers follow the same contour.
                        let upper = y == THIGH_TOP[1][0];
                        let width = if upper { 1.24 } else { 1.064 };
                        let depth = if upper { 1.64 } else { 1.245 };
                        ring.centre.x -= x.signum() * 0.005;
                        if upper {
                            ring.centre.z += 0.014;
                            ring.centre.y = hip.y - 0.031;
                        }
                        for axis in [&mut ring.u, &mut ring.v] {
                            axis.x *= width;
                            axis.z *= depth;
                            if upper {
                                axis.y = -0.125 * axis.z;
                            }
                        }
                    }
                    ring
                })
                .collect();
            p.slot(slot).loft(
                &rings,
                n,
                false,
                Cap::Point(hip + Vec3::Y * (THIGH_DOME + k)),
                Cap::Open,
            );
        };
        short_leg(&mut p, "shorts", 0.0);
        if hi {
            // The quadriceps taper faster on the outside of the
            // thigh. The inner teardrop reaches lower, above the knee.
            let quad = shorts_end.lerp(knee, 0.60) + Vec3::new(-x.signum() * 0.0016, 0.0, -0.0018);
            let rings = [
                Ring::circle(shorts_end, Vec3::NEG_Y, 0.057),
                Ring::circle(quad, Vec3::NEG_Y, 0.052),
                Ring::circle(knee, Vec3::NEG_Y, 0.0475),
            ];
            p.slot("skin").loft(&rings, n, false, Cap::Open, Cap::Open);
        } else {
            p.slot("skin")
                .tube(shorts_end, knee, 0.057, 0.048, n, false);
        }
        p.attach(&mut m, thigh);
        opt_node(&mut m, opt::SUIT_THIGH[s], thigh, |p| {
            short_leg(p, "jersey", 0.004)
        });
        opt_node(&mut m, opt::SHORTS_LONG[s], thigh, |p| {
            p.slot("shorts").tube(
                shorts_end + Vec3::Y * 0.01,
                shorts_end - Vec3::Y * 0.07,
                0.063,
                0.059,
                n,
                false,
            )
        });
        opt_node(&mut m, opt::TIGHTS_THIGH[s], thigh, |p| {
            p.slot("shorts")
                .tube(shorts_end + Vec3::Y * 0.01, knee, 0.062, 0.052, n, false)
        });
        let shin = m.add(Node::new(SHIN[s], Some(thigh), Vec3::NEG_Y * body::THIGH));
        let mut p = Parts::new();
        let ankle = knee - Vec3::Y * body::SHIN;
        let sock = ankle + Vec3::Y * 0.11;
        let calf = [knee, knee - Vec3::Y * 0.12 + Vec3::Z * 0.012, sock];
        // The skin under the socks (bug 2026-12-19: holes at the back of
        // the socks' top end). The calf bulges backwards and tapers to
        // the ankle; the socks were round tubes about the shin's straight
        // axis with their own ring orientation, so the calf came out
        // through the back of the tall socks' top 6 cm (by up to 4 mm),
        // its corners out between the socks' corners (the rings turned
        // against each other), and the standard sock's top ring lay on
        // the calf's last ring (flickering). Now the calf ends 2 cm
        // inside the standard sock (on its own line, so its look above
        // stays) and every sock is built on the calf's own rings, a
        // little wider ([`sock_shell`]).
        let calf_end = calf[2] + (calf[2] - calf[1]) * (CALF_INSIDE / 0.2);
        let calf_path = [calf[0], calf[1], calf_end];
        let calf_radii = [0.048, 0.054, 0.036 - 0.018 * (CALF_INSIDE / 0.2)];
        let calf_rings = crate::mesh::sweep_rings(&calf_path, &calf_radii);
        shin_shell(p.slot("skin"), &calf_rings, 0.05, detail);
        sock_shell(
            p.slot("sock"),
            &calf_rings,
            ankle,
            &[(0.11, 0.036)],
            0.033,
            n,
        );
        p.attach(&mut m, shin);
        opt_node(&mut m, opt::TIGHTS_SHIN[s], shin, |p| {
            let rings = crate::mesh::sweep_rings(&calf, &[0.052, 0.058, 0.04]);
            shin_shell(p.slot("shorts"), &rings, 0.054, detail);
            p.slot("shorts")
                .tube(sock, ankle + Vec3::Y * 0.02, 0.04, 0.037, n, false);
        });
        let tall = |p: &mut Parts, slot: &'static str| {
            sock_shell(
                p.slot(slot),
                &calf_rings,
                ankle,
                &[(0.23, 0.05), (0.11, 0.04)],
                0.037,
                n,
            );
        };
        opt_node(&mut m, opt::SOCK_TALL[s], shin, |p| tall(p, "sock"));
        opt_node(&mut m, opt::SOCK_AERO[s], shin, |p| tall(p, "sock_aero"));
        let foot = m.add(Node::new(FOOT[s], Some(shin), Vec3::NEG_Y * body::SHIN));
        let mut p = Parts::new();
        if hi {
            p.slot("sock")
                .ellipsoid(ankle, Vec3::splat(0.035), Quat::IDENTITY, 4, n);
        }
        p.attach(&mut m, foot);
        // Shoes: heel to toe along -Z, the sole at the cleat's height.
        let sole = ankle.y + body::CLEAT[1];
        let shoe = |p: &mut Parts, slot: &'static str, k: f32, toe: f32| {
            if hi {
                cycling_shoe(p.slot(slot), ankle, k, toe);
                return;
            }
            let r = |z: f32, hw: f32, top: f32| Ring {
                centre: Vec3::new(x, 0.5 * (sole - k + top), ankle.z + z),
                u: Vec3::X * (hw + k),
                v: Vec3::Y * (0.5 * (top - sole + k)),
            };
            p.slot(slot).loft(
                &[
                    r(0.055 + k, 0.036, ankle.y + 0.0 + 2.0 * k),
                    r(-0.02, 0.045, ankle.y - 0.005 + k),
                    r(-0.12, 0.045, ankle.y - 0.04 + k),
                    r(-0.19, 0.035 - toe, ankle.y - 0.06 + k),
                ],
                n,
                false,
                Cap::Flat,
                Cap::Point(Vec3::new(x, sole + 0.012, ankle.z - 0.215 - k - toe)),
            );
        };
        opt_node(&mut m, opt::SHOE_ROAD[s], foot, |p| {
            shoe(p, "shoe", 0.0, 0.0)
        });
        // Race shoes: sleeker, a longer pointed toe, carbon black.
        opt_node(&mut m, opt::SHOE_RACE[s], foot, |p| {
            shoe(p, "shoe_race", 0.0, 0.006)
        });
        // Overshoes: over the shoe and up the ankle.
        opt_node(&mut m, opt::OVERSHOE[s], foot, |p| {
            shoe(p, "overshoe", 0.005, 0.0);
            p.slot("overshoe").tube(
                ankle - Vec3::Y * 0.01,
                ankle + Vec3::Y * 0.08,
                0.046,
                0.04,
                n,
                false,
            );
        });
        m.add(Node::new(CLEAT[s], Some(foot), v(body::CLEAT)));
    }
    // Torso: jersey, from the waist to the shoulders.
    let pivot = v(TORSO_PIVOT);
    let torso = m.add(Node::new(TORSO, Some(pelvis), pivot));
    let mut p = Parts::new();
    let t = |y: f32, hw: f32, hd: f32, z: f32| ring(pivot.y + y, hw, hd, pivot.z + z);
    let neck = pivot + Vec3::Y * body::TORSO;
    // The shoulders slope up to the collar round the neck (the trapezius
    // under the jersey; bug 2026-11-28), whose opening dips into the
    // jersey: the neck goes into it, never stands on a flat cone.
    let collar = jersey_collar();
    let (verts, tris) = jersey_mesh(detail, hi.then_some(collar));
    p.slot("jersey").add_smooth(&verts, &tris);
    if hi {
        shoulder_normals(p.slot("jersey"));
    }
    if !hi {
        let shoulders = jersey_rings()[JERSEY_SHELL.len() - 1];
        p.slot("jersey").loft(
            &[shoulders, collar],
            jersey_sides(detail),
            false,
            Cap::Open,
            Cap::Point(neck + Vec3::new(0.0, -neck::COLLAR_DIP, neck::COLLAR[3])),
        );
    }
    if hi {
        // The jersey's zip in the accent colour runs down the chest: a
        // band 6 mm wide just in front of the jersey's middle, with a
        // point on every row of the shell, so on the feminine bodies it
        // follows the chest's arc ([`crate::figure::warp`]).
        let sides = jersey_sides(detail);
        let hem = jersey_rings()[0];
        let rows =
            [collar.centre + collar.v, yoke(1.0, 0.0)]
                .into_iter()
                .chain(ZIP_ROWS.into_iter().chain([0.03]).map(|h| {
                    shell_corner(sides, sides / 4, pivot.y + h, 0.0).expect("on the shell")
                }))
                .chain([hem.centre + hem.v]);
        let mut band = Vec::new();
        for front in rows {
            for x in [-ZIP_HALF_WIDTH, ZIP_HALF_WIDTH] {
                band.push(Vec3::new(x, front.y, front.z - ZIP_OUT));
            }
        }
        let tris: Vec<[u32; 3]> = (0..band.len() as u32 / 2 - 1)
            .flat_map(|i| {
                let (a, b, c, d) = (2 * i, 2 * i + 1, 2 * i + 2, 2 * i + 3);
                [[a, b, c], [b, d, c]]
            })
            .collect();
        p.slot("accent").add_smooth(&band, &tris);
    }
    // The bib's top inside the jersey, carried by the torso: a lid in the
    // bib's colour across the jersey 2.5 cm above the hem's middle, 8 mm
    // inside it. A look up under the hem (the jersey rides up at the back
    // in the crouch) meets the bib, not the hollow torso.
    let lid_y = jersey_rings()[0].centre.y + 0.025;
    let sides = jersey_sides(detail);
    let rim: Vec<Vec3> = (0..sides)
        .map(|k| shell_corner(sides, k, lid_y, -0.008).expect("below the shoulders"))
        .collect();
    let mut lid = vec![rim.iter().copied().sum::<Vec3>() / sides as f32];
    lid.extend(&rim);
    let fan: Vec<[u32; 3]> = (0..sides)
        .map(|k| [0, 1 + (k + 1) % sides, 1 + k])
        .collect();
    p.slot("shorts").add_flat(&lid, &fan);
    p.attach(&mut m, torso);
    // The base bodies (spec §14 Phase 4, 4N N2, 4S F2): the shoulders'
    // caps, on the jersey (near model only: one far body
    // for all, N9). The caps sit where body A's do; the figure's outline
    // ([`crate::figure::warp`]) brings them in with the shoulders.
    for (k, name) in opt::SHOULDERS.iter().enumerate() {
        // Half height and half depth: A; B rounder and smaller; B-athletic
        // fuller (shoulder muscle); B-curvy like B; C in between.
        let [high, deep] = [
            [0.050, 0.057],
            [0.047, 0.053],
            [0.050, 0.057],
            [0.047, 0.054],
            [0.048, 0.055],
        ][k];
        opt_node(&mut m, name, torso, |p| {
            if hi {
                for s in [-1.0f32, 1.0] {
                    // Lying along the shoulder, its ends under the
                    // collar's slope and in the sleeve's ball: the line
                    // from the neck runs out to the arm without a notch.
                    let rings = [
                        (0.064, 0.466, 0.77),
                        (0.127, 0.452, 1.00),
                        (0.181, 0.447, 0.91),
                    ]
                    .map(|(x, y, k)| Ring {
                        centre: pivot + Vec3::new(s * x, y, 0.0),
                        u: Vec3::Y * high * k,
                        v: Vec3::Z * deep * k,
                    });
                    p.slot("jersey")
                        .loft(&rings, n, false, Cap::Open, Cap::Open);
                }
                shoulder_normals(p.slot("jersey"));
            }
        });
    }
    // The chests (4S F2) are no pieces of their own: the figure's warp
    // shapes the jersey's front ([`crate::figure::Chest`]).
    // The back pockets (spec §2.6) and the anchors at their openings.
    let (panel, band, anchors) = pockets(detail);
    let i = m.add(Node::new(POCKETS, Some(torso), Vec3::ZERO));
    panel.attach(&mut m, i);
    let i = m.add(Node::new(POCKET_BAND, Some(torso), Vec3::ZERO));
    band.attach(&mut m, i);
    for (name, (at, out)) in POCKET_ANCHORS.iter().zip(anchors) {
        let i = m.add(Node::new(name, Some(torso), at - pivot));
        m.nodes[i].rotation = Quat::from_rotation_arc(Vec3::Z, out);
    }
    // Kit patterns: a chest band and a diagonal sash (one of them shown).
    let band = m.add(Node::new(KIT_BAND, Some(torso), Vec3::ZERO));
    let mut p = Parts::new();
    p.slot("accent").loft(
        &[t(0.2, 0.17, 0.11, 0.0), t(0.3, 0.183, 0.119, 0.005)],
        n + 4,
        false,
        Cap::Open,
        Cap::Open,
    );
    p.attach(&mut m, band);
    let sash = m.add(Node::new(KIT_SASH, Some(torso), Vec3::ZERO));
    let mut p = Parts::new();
    let tilt = Quat::from_rotation_z(0.62);
    let c = pivot + Vec3::new(0.0, 0.25, 0.0);
    let sring = |dy: f32, k: f32| Ring {
        centre: c + tilt * Vec3::new(0.0, dy, 0.0),
        u: tilt * Vec3::X * 0.215 * k,
        v: Vec3::NEG_Z * 0.122 * k,
    };
    p.slot("accent").loft(
        &[sring(-0.04, 1.0), sring(0.04, 1.0)],
        n + 4,
        false,
        Cap::Open,
        Cap::Open,
    );
    p.attach(&mut m, sash);
    // The neck on its own joint (bug 2026-11-28), the head on top of it.
    let neck_node = m.add(Node::new(NECK, Some(torso), Vec3::Y * body::TORSO));
    let mut p = Parts::new();
    neck_skin(p.slot("skin"), detail);
    p.attach(&mut m, neck_node);
    // Head: skull, face (nose).
    let head = m.add(Node::new(HEAD, Some(neck_node), v(HEAD_JOINT)));
    let mut p = Parts::new();
    let skull = skull_centre();
    skull_skin(p.slot("skin"), skull, detail);
    p.attach(&mut m, head);
    // Hair styles (spec 4C: generated, own work; 4N *Hair*: one piece a
    // style, `crate::hair`; the far model keeps the first shapes).
    // (4S F4: the near pieces' tails and braids hang from a short chain
    // of joints below the piece's node, so they swing; the far model's
    // keep a still pose.)
    for (k, name) in crate::hair::PIECES.iter().enumerate() {
        hair_node(
            &mut m,
            name,
            head,
            hi,
            crate::hair::Fit::Helmet,
            k,
            skull,
            detail,
        );
    }
    // The fringe (4S F4): an extra on any style.
    opt_node(&mut m, opt::HAIR_FRINGE, head, |p| {
        if hi {
            *p = crate::hair::set().fringe[0].clone();
        } else {
            crate::hair::far::fringe(p, skull, detail, false);
        }
    });
    // The face (eyes, brows, ears, lips, chin).
    opt_node_face(&mut m, head, detail);
    hair_and_face(&mut m, head, skull, detail);
    // The bare-head hair (Q28): each piece with its full volume, as it
    // falls without a helmet.
    for (k, (_, name)) in HAIR_BARE.iter().enumerate() {
        hair_node(
            &mut m,
            name,
            head,
            hi,
            crate::hair::Fit::Bare,
            k,
            skull,
            detail,
        );
    }
    opt_node(&mut m, opt::HAIR_FRINGE_BARE, head, |p| {
        if hi {
            *p = crate::hair::set().fringe[1].clone();
        } else {
            crate::hair::far::fringe(p, skull, detail, true);
        }
    });
    // Glasses (free): the sport wrap and round frames.
    opt_node(&mut m, opt::GLASSES_SPORT, head, |p| {
        if hi {
            // A wrap shield in front of the eyes (4N *Faces*: the old one
            // was an ellipsoid half in the head; the sculpted face would
            // come through it): one curved lens from temple to temple,
            // a centimetre off the brows, notched over the nose, and the
            // arms back to the ears.
            const COLS: usize = 11;
            let u_of = |k: usize| k as f32 / (COLS - 1) as f32 * 2.0 - 1.0;
            let at = |k: usize, y: f32, lift: f32| {
                let phi = u_of(k) * 62f32.to_radians();
                let (rx, rz) = face::SPORT_GLASSES;
                let r = 1.0 / ((phi.sin() / rx).powi(2) + (phi.cos() / rz).powi(2)).sqrt() + lift;
                skull + Vec3::new(r * phi.sin(), y, -0.012 - r * phi.cos())
            };
            let mut verts = Vec::new();
            for row in 0..3 {
                for k in 0..COLS {
                    let u = u_of(k);
                    let y = match row {
                        0 => 0.028 - 0.004 * u * u,
                        1 => 0.013,
                        _ => -0.009 + 0.008 * (-(u / 0.16).powi(2)).exp() + 0.008 * u * u,
                    };
                    verts.push(at(k, y, if row == 1 { 0.002 } else { 0.0 }));
                }
            }
            let mut tris = Vec::new();
            for row in 0..2 {
                for k in 0..COLS - 1 {
                    let a = (row * COLS + k) as u32;
                    let (b, c, d) = (a + 1, a + COLS as u32, a + COLS as u32 + 1);
                    tris.extend([[a, b, c], [b, d, c]]);
                }
            }
            p.slot("lens").add_smooth(&verts, &tris);
            for k in [0, COLS - 1] {
                let side = u_of(k);
                p.slot("lens").tube(
                    at(k, 0.02, -0.001),
                    skull + Vec3::new(side * 0.079, 0.012, -0.01),
                    0.002,
                    0.002,
                    3,
                    false,
                );
            }
        }
    });
    opt_node(&mut m, opt::GLASSES_ROUND, head, |p| {
        if hi {
            // Round glasses with clear lenses (4N *Faces*: the eyes show
            // through them): a thin rim and a clear disc 14 mm in front
            // of each eye, the bridge on the nose, the temples back over
            // the ears.
            use face::ROUND_GLASSES as g;
            for x in [-g.0[0], g.0[0]] {
                let c = skull + Vec3::new(x, g.0[1], g.0[2]);
                p.slot("metal").torus(c, Vec3::Z, g.1, 0.0011, 10, 3, 0.0);
                let rim: Vec<Vec3> = std::iter::once(c)
                    .chain((0..10).map(|k| {
                        let a = k as f32 / 10.0 * std::f32::consts::TAU;
                        c + Vec3::new(a.cos(), a.sin(), 0.0) * g.1
                    }))
                    .collect();
                // The lens' front (towards −z).
                let tris: Vec<[u32; 3]> =
                    (0..10u32).map(|k| [0, 1 + (k + 1) % 10, 1 + k]).collect();
                p.slot("lens_clear").add_smooth(&rim, &tris);
            }
            let y = g.0[1] + 0.006;
            p.slot("metal").tube(
                skull + Vec3::new(-(g.0[0] - g.1), y, g.0[2]),
                skull + Vec3::new(g.0[0] - g.1, y, g.0[2]),
                0.0011,
                0.0011,
                3,
                false,
            );
            for x in [-1.0f32, 1.0] {
                p.slot("metal").tube(
                    skull + Vec3::new(x * (g.0[0] + g.1), g.0[1] + 0.004, g.0[2]),
                    skull + Vec3::new(x * 0.079, 0.012, -0.01),
                    0.0011,
                    0.0011,
                    3,
                    false,
                );
            }
        }
    });
    // The cycling glasses (4C): `crate::glasses`; like the free ones not
    // drawn on the far rider.
    for (k, node) in opt::GLASSES_PAIRS.into_iter().enumerate() {
        opt_node(&mut m, node, head, |p| {
            if hi {
                *p = crate::glasses::build(k, skull);
            }
        });
    }
    // Head wear: road helmet, lightweight and aero road helmets, the
    // time-trial helmet, the cotton cap.
    let dome = |rx: f32, ry: f32, rz: f32, c: Vec3, bands: u32| -> Vec<Ring> {
        (0..bands)
            .map(|j| {
                let a = std::f32::consts::FRAC_PI_2 * j as f32 / bands as f32;
                Ring {
                    centre: c + Vec3::Y * (ry * a.sin()),
                    u: Vec3::X * (rx * a.cos()),
                    v: Vec3::NEG_Z * (rz * a.cos()),
                }
            })
            .collect()
    };
    // The helmets (spec §2.6, v3.40): crate::helmet.
    for h in crate::helmet::Helmet::ALL {
        opt_node(&mut m, h.node(), head, |p| {
            crate::helmet::build(p, h, skull, detail)
        });
    }
    opt_node(&mut m, CAP, head, |p| {
        let cc = skull + Vec3::new(0.0, 0.035, 0.0);
        p.slot("helmet").loft(
            &dome(0.087, 0.07, 0.1, cc, if hi { 4 } else { 2 }),
            n + 4,
            false,
            Cap::Open,
            Cap::Point(cc + Vec3::Y * 0.072),
        );
        p.slot("jersey").loft(
            &[
                Ring {
                    centre: cc - Vec3::Y * 0.012,
                    u: Vec3::X * 0.088,
                    v: Vec3::NEG_Z * 0.101,
                },
                Ring {
                    centre: cc + Vec3::Y * 0.02,
                    u: Vec3::X * 0.086,
                    v: Vec3::NEG_Z * 0.099,
                },
            ],
            n + 4,
            false,
            Cap::Open,
            Cap::Open,
        );
        // Short brim, flipped up a little, out under the helmet's brow.
        p.slot("jersey").cuboid(
            cc + Vec3::new(0.0, 0.012, -0.125),
            Vec3::new(0.065, 0.004, 0.035),
            Quat::from_rotation_x(0.35),
        );
    });
    // Arms.
    for s in 0..2 {
        let sx = if s == 0 {
            -SHOULDER_HALF_WIDTH
        } else {
            SHOULDER_HALF_WIDTH
        };
        let shoulder = pivot + Vec3::new(sx, SHOULDER_HEIGHT, 0.0);
        let upper = m.add(Node::new(
            UPPER_ARM[s],
            Some(torso),
            Vec3::new(sx, SHOULDER_HEIGHT, 0.0),
        ));
        let mut p = Parts::new();
        let sleeve = shoulder - Vec3::Y * 0.16;
        let elbow = shoulder - Vec3::Y * body::UPPER_ARM;
        let ball = if hi { SHOULDER_BALL } else { SHOULDER_BALL_FAR };
        limb_with_ball(p.slot("jersey"), shoulder, sleeve, SLEEVE_RADII, ball, n);
        if hi {
            shoulder_normals(p.slot("jersey"));
            // The triceps round out the back of the arm below the cuff.
            // Keep the entire section inside even the fitted long sleeve.
            let muscle = sleeve.lerp(elbow, 0.35) + Vec3::Z * 0.001;

            let rings = [
                Ring::circle(sleeve, Vec3::NEG_Y, 0.042),
                Ring::circle(muscle, Vec3::NEG_Y, 0.043),
                Ring::circle(elbow, Vec3::NEG_Y, 0.0355),
            ];
            p.slot("skin").loft(&rings, n, false, Cap::Open, Cap::Open);
        } else {
            p.slot("skin").tube(sleeve, elbow, 0.042, 0.037, n, false);
        }
        p.attach(&mut m, upper);
        // Sleeves to the elbow (aero jersey, skinsuit, long sleeves).
        opt_node(&mut m, opt::SLEEVE_UPPER[s], upper, |p| {
            p.slot("jersey")
                .tube(sleeve + Vec3::Y * 0.01, elbow, 0.046, 0.041, n, false)
        });
        let fore = m.add(Node::new(
            FOREARM[s],
            Some(upper),
            Vec3::NEG_Y * body::UPPER_ARM,
        ));
        let mut p = Parts::new();
        let wrist = elbow - Vec3::Y * body::FOREARM;
        if hi {
            limb_with_ball(
                p.slot("skin"),
                elbow,
                wrist,
                (glove::ELBOW, glove::WRIST),
                FOREARM_PROFILE,
                n,
            );
        } else {
            p.slot("skin").tube(elbow, wrist, 0.037, 0.026, n, false);
        }
        p.attach(&mut m, fore);
        opt_node(&mut m, opt::SLEEVE_LONG[s], fore, |p| {
            let end = wrist + Vec3::Y * 0.01;
            if hi {
                limb_with_ball(p.slot("jersey"), elbow, end, (0.042, 0.03), ELBOW_BALL, n);
            } else {
                p.slot("jersey").tube(elbow, end, 0.041, 0.03, n, false);
            }
        });
        let ns = hand::palm_sign(s);
        // (Before the hand's node: the files list a node's children in
        // order.) The cuffs (near model): on the forearm, hugging it (bug
        // 2026-11-28: a stiff tube on the hand, far wider than the wrist,
        // that floated off the arm when the wrist bent).
        for (names, cuff) in [
            (opt::GLOVE_MITT_CUFF, glove::MITT),
            (opt::GLOVE_GEL_CUFF, glove::GEL),
            (opt::GLOVE_FULL_CUFF, glove::FULL),
            (opt::GLOVE_WINTER_CUFF, glove::WINTER),
        ] {
            opt_node(&mut m, names[s], fore, |p| {
                if hi {
                    glove::cuff(p, wrist, cuff, ns, n);
                }
            });
        }
        let hand = m.add(Node::new(HAND[s], Some(fore), Vec3::NEG_Y * body::FOREARM));
        // Gloves round the bar: fingers forward of the grip point.
        let palm = wrist - Vec3::Y * 0.06 + Vec3::Z * -0.005;
        opt_node(&mut m, opt::GLOVE_MITT[s], hand, |p| {
            // Near: the hand shapes are the glove.
            if !hi {
                p.slot("glove")
                    .ellipsoid(palm, Vec3::new(0.03, 0.055, 0.03), Quat::IDENTITY, 4, n)
            }
        });
        opt_node(&mut m, opt::GLOVE_GEL[s], hand, |p| {
            if hi {
                // The padded back in a light grey, on the back of the hand.
                p.slot("glove_pad").ellipsoid(
                    wrist + Vec3::new(-ns * (hand::PALM_HALF[0] + 0.002), hand::PALM_Y, 0.0),
                    Vec3::new(0.004, 0.03, 0.028),
                    Quat::IDENTITY,
                    3,
                    n,
                );
                return;
            }
            p.slot("glove")
                .ellipsoid(palm, Vec3::new(0.031, 0.056, 0.031), Quat::IDENTITY, 4, n);
            // The padded back in a light grey.
            p.slot("glove_pad").ellipsoid(
                palm + Vec3::new(if s == 0 { -0.012 } else { 0.012 }, 0.01, 0.0),
                Vec3::new(0.024, 0.03, 0.026),
                Quat::IDENTITY,
                3,
                n,
            );
        });
        opt_node(&mut m, opt::GLOVE_FULL[s], hand, |p| {
            if hi {
                return;
            }
            p.slot("glove").ellipsoid(
                palm - Vec3::Y * 0.01,
                Vec3::new(0.032, 0.07, 0.032),
                Quat::IDENTITY,
                4,
                n,
            )
        });
        opt_node(&mut m, opt::GLOVE_WINTER[s], hand, |p| {
            if hi {
                return;
            }
            p.slot("glove").ellipsoid(
                palm - Vec3::Y * 0.01,
                Vec3::new(0.038, 0.075, 0.038),
                Quat::IDENTITY,
                4,
                n,
            );
        });
        // The hands' shapes (4N, the hands): near model only.
        if hi {
            for shape in hand::HandShape::ALL {
                opt_node(&mut m, hand::node(shape, s), hand, |p| {
                    hand_parts(p, wrist, shape, s)
                });
            }
        }
        m.add(Node::new(GRIP[s], Some(hand), Vec3::NEG_Y * body::HAND));
    }
    m
}

/// One hand shape's parts ([`hand`]) at the wrist `wrist` (rest-pose model
/// coordinates).
fn hand_parts(p: &mut Parts, wrist: Vec3, shape: hand::HandShape, side: usize) {
    // The palm and the back of the hand: tapered, the heel and the thumb's
    // ball rounded, the knuckles raised (`hand::palm`).
    let (verts, tris) = hand::palm(side);
    let verts: Vec<Vec3> = verts.into_iter().map(|q| wrist + q).collect();
    p.slot("glove").add_smooth(&verts, &tris);
    let sides = 5;
    let digit = |p: &mut Parts, d: &hand::Digit, r0: f32| {
        let pts: Vec<Vec3> = d.points.iter().map(|q| wrist + *q).collect();
        let n = pts.len();
        let radius = |k: usize| r0 + (hand::TIP_RADIUS - r0) * k as f32 / (n - 1) as f32;
        let base: Vec<f32> = (0..=d.base_end).map(radius).collect();
        let tip: Vec<f32> = (d.base_end..n).map(radius).collect();
        p.slot("glove")
            .sweep(&pts[..=d.base_end], &base, sides, true);
        p.slot("fingertip")
            .sweep(&pts[d.base_end..], &tip, sides, true);
    };
    for f in hand::fingers(shape, side) {
        digit(p, &f, hand::FINGER_RADIUS);
    }
    digit(p, &hand::thumb(shape, side), hand::FINGER_RADIUS + 0.001);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pose::RiderRig;
    use crate::stable::Stable;

    #[test]
    fn a_flat_sole_covers_the_cleat_and_the_toe_curls_up() {
        for (cover, toe) in [(0.0, 0.0), (0.0, 0.006), (0.005, 0.0)] {
            let mut shoe = Shape::default();
            cycling_shoe(&mut shoe, Vec3::ZERO, cover, toe);
            assert_eq!(shoe.positions.len(), shoe.colors.len());
            let [_, sole, cleat] = body::CLEAT;
            let floor = sole - cover;
            let mut support = [false; 2];
            let mut tip = false;
            for (p, colour) in shoe.positions.iter().zip(shoe.colours()) {
                assert!(p.y >= floor);
                if p.z < -0.18 {
                    assert!(p.y > floor);
                    tip = true;
                }
                if p.y == floor {
                    assert!(colour[0] < 0.2 && colour[3] == 1.0);
                    support[usize::from(p.z < cleat)] = true;
                }
            }
            assert!(tip && support == [true, true]);
            // A face on the flat part of the sole points down, and
            // the shoe is closed, with opposite winding on each edge.
            let mut edges = std::collections::BTreeMap::new();
            let (triangles, extra) = shoe.indices.as_chunks::<3>();
            assert!(extra.is_empty());
            for t in triangles {
                let [a, b, c] = t.map(|i| shoe.positions[i as usize]);
                let n = (b - a).cross(c - a);
                assert!(n.length_squared() > 0.0);
                if a.y == floor && b.y == floor && c.y == floor {
                    assert!(n.y < 0.0);
                }
                for (u, v) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                    let uses = edges.entry((u.min(v), u.max(v))).or_insert([0, 0]);
                    uses[usize::from(u > v)] += 1;
                }
            }
            assert!(edges.values().all(|e| *e == [1, 1]));
        }
    }

    #[test]
    fn glove_fit_tracks_the_actual_tapered_forearm() {
        let model = build(Detail::High);
        for name in crate::pose::nodes::FOREARM {
            let node = &model.nodes[model.node(name).unwrap()];
            let mut in_taper = false;
            for [x, y, z] in node.primitives.iter().flat_map(|p| &p.positions).copied() {
                if y > 0.0 {
                    continue;
                }
                let d = body::FOREARM + y;
                let r = (x * x + z * z).sqrt();
                assert!(
                    (r - glove::forearm_radius(d)).abs() < 0.00001,
                    "{name} at {d}: {r}"
                );
                in_taper |= d > 0.05 && d < body::FOREARM * 0.65;
            }
            assert!(in_taper);
        }
    }

    #[test]
    fn the_near_jersey_is_joined_right_up_to_the_collar() {
        let (points, tris) = jersey_mesh(Detail::High, Some(jersey_collar()));
        let mut edges = std::collections::BTreeMap::new();
        for [a, b, c] in tris {
            for (p, q) in [(a, b), (b, c), (c, a)] {
                assert_ne!(p, q);
                let used = edges.entry((p.min(q), p.max(q))).or_insert([0, 0]);
                used[usize::from(p > q)] += 1;
            }
        }
        let mut open = 0;
        for ((p, q), used) in edges {
            if used != [1, 1] {
                assert_eq!(used[0] + used[1], 1);
                for i in [p, q] {
                    assert!(above_hem(points[i as usize]).abs() < 1e-5);
                }
                open += 1;
            }
        }
        assert!(open >= jersey_sides(Detail::High));
    }

    /// The newk.it kit's chest wordmark (spec 14 Phase 8, 8E) faces the
    /// front for every build: the pattern sits in the rest coordinates
    /// and the build scales the torso by its girth, so at the wordmark's
    /// ends the surface turns less than 50° from straight ahead.
    #[test]
    fn the_newkit_chest_wordmark_faces_the_front_for_every_build() {
        use ocw_core::kit::newkit::{chest_extent, layout::*};
        use ocw_core::{Age, BaseBody, BodyShape, Character};
        let (right, left) = chest_extent();
        let facing = |u: f32, g: Vec3| {
            let a = u / ROUND;
            (a.sin() / (SEMI[0] * g.x))
                .atan2_st(a.cos() / (SEMI[1] * g.z))
                .to_degrees()
        };
        for shape in BodyShape::ALL {
            for base in BaseBody::ALL {
                for age in Age::ALL {
                    let c = Character {
                        shape,
                        base,
                        age,
                        ..Default::default()
                    };
                    let g = girth_of(TORSO, &c);
                    for u in [right, left] {
                        let f = facing(u, g);
                        assert!(f < 50.0, "{shape:?} {base:?} {age:?}: {f}°");
                    }
                }
            }
        }
    }

    /// The model's nodes with only the base look's optional nodes.
    fn base_only(m: &Model) -> Vec<usize> {
        let shown = base_visible();
        let hidden: Vec<usize> = optional()
            .into_iter()
            .filter(|n| !shown.contains(n))
            .filter_map(|n| m.node(n))
            .collect();
        (0..m.nodes.len())
            .filter(|i| !hidden.iter().any(|h| m.is_below(*i, *h)))
            .collect()
    }

    fn triangles(m: &Model, nodes: &[usize]) -> usize {
        nodes
            .iter()
            .flat_map(|i| &m.nodes[*i].primitives)
            .map(|p| p.indices.len() / 3)
            .sum()
    }

    /// Regression (2026-11-28, the Blender round trip of the sculpted
    /// face): Blender gives every primitive of a mesh with a colour
    /// attribute vertex colours, so a node whose parts are partly coloured
    /// (the glint beside the coloured iris) came back changed. Every node
    /// of the near and the far rider is coloured in all its parts or none.
    #[test]
    fn a_node_is_coloured_in_all_its_parts_or_none() {
        for detail in [Detail::High, Detail::Low] {
            let m = build(detail);
            for n in &m.nodes {
                let coloured = n.primitives.iter().filter(|p| !p.colors.is_empty());
                let count = coloured.count();
                assert!(
                    count == 0 || count == n.primitives.len(),
                    "{detail:?} {}: {count} of {} parts coloured",
                    n.name,
                    n.primitives.len()
                );
            }
        }
    }

    /// Regression (2026-11-17, "the palm is a plain box"): the palm is a
    /// closed, smooth shape – narrower at the wrist than at the knuckles,
    /// the thumb's ball raised on the inner face, the knuckles on the back
    /// – with few triangles, and its inner face stays out of every bar and
    /// hood the hand holds.
    #[test]
    fn the_palm_is_shaped_and_stays_out_of_the_bars() {
        use hand::{HandShape, palm, palm_sign};
        for side in 0..2 {
            let n = palm_sign(side);
            let (v, tris) = palm(side);
            assert!(tris.len() <= 220, "{} triangles", tris.len());
            assert!(v.len() > 8, "not a box");
            // Closed: every edge in two triangles, once each way.
            let mut edges = std::collections::HashMap::new();
            for t in &tris {
                for k in 0..3 {
                    *edges.entry((t[k], t[(k + 1) % 3])).or_insert(0) += 1;
                }
            }
            for ((a, b), c) in &edges {
                assert_eq!(*c, 1, "edge {a}-{b}");
                assert_eq!(edges.get(&(*b, *a)), Some(&1), "edge {a}-{b} open");
            }
            // Outward faces.
            for t in &tris {
                let [a, b, c] = t.map(|i| v[i as usize]);
                let centre = (a + b + c) / 3.0;
                let out = centre - Vec3::new(0.0, hand::PALM_Y, 0.0);
                assert!((b - a).cross(c - a).dot(out) > 0.0, "{t:?}");
            }
            // Tapered: the width (z) near the wrist and at the knuckles.
            let width = |y0: f32, y1: f32| {
                let zs = v.iter().filter(|q| q.y <= y0 && q.y >= y1).map(|q| q.z);
                zs.clone().fold(f32::MIN, f32::max) - zs.fold(f32::MAX, f32::min)
            };
            let (wrist, knuckles) = (width(-0.01, -0.03), width(-0.065, -0.085));
            assert!(wrist + 0.008 < knuckles, "{wrist} vs {knuckles}");
            // The thumb's ball stands out of the inner face; the knuckles
            // out of the back.
            let inner = |pick: &dyn Fn(&Vec3) -> bool| {
                v.iter()
                    .filter(|q| pick(q))
                    .map(|q| n * q.x)
                    .fold(f32::MIN, f32::max)
            };
            let ball = inner(&|q| q.z < -0.01 && (-0.04..=-0.02).contains(&q.y));
            let flat = inner(&|q| (-0.08..=-0.06).contains(&q.y));
            assert!(ball > flat + 0.003, "thumb ball {ball} vs {flat}");
            let back = |pick: &dyn Fn(&Vec3) -> bool| {
                v.iter()
                    .filter(|q| pick(q))
                    .map(|q| -n * q.x)
                    .fold(f32::MIN, f32::max)
            };
            let knuckle = back(&|q| (-0.09..=-0.078).contains(&q.y));
            let mid = back(&|q| (-0.06..=-0.04).contains(&q.y));
            assert!(knuckle > mid + 0.0005, "knuckles {knuckle} vs {mid}");
            // Out of what the hand holds: every vertex outside the bar's
            // (or the hood's) radius in the hand's frame.
            for shape in HandShape::ALL {
                let (Some(r), Some(c)) = (shape.wrap_radius(), hand::bar_centre(shape, side))
                else {
                    continue;
                };
                let axis = hand::bar_axis(shape);
                for q in &v {
                    let d = (*q - c).cross(axis).length();
                    assert!(d >= r - 0.0004, "{shape:?} {side}: {q} {d:.4} < {r}");
                }
            }
        }
    }

    #[test]
    fn the_rider_has_its_rig_and_stays_low_poly() {
        let m = build(Detail::High);
        for name in REQUIRED {
            assert!(m.node(name).is_some(), "{name}");
        }
        let rig = RiderRig::from_model(&m).unwrap();
        assert!((rig.leg() - 0.86).abs() < 1e-5);
        assert!((rig.forearm - 0.33).abs() < 1e-5);
        // One hand shape per hand is shown at a time.
        let others = hand::others(hand::HandShape::Relaxed);
        let shown: Vec<usize> = base_only(&m)
            .into_iter()
            .filter(|i| {
                !others
                    .iter()
                    .any(|o| m.node(o).is_some_and(|h| m.is_below(*i, h)))
            })
            .collect();
        let tris = triangles(&m, &shown);
        assert!((1500..6000).contains(&tris), "{tris} triangles");
        // Every variant at once (one hand shape per hand is drawn; six
        // shapes since the handshake grip, Q31).
        // (With the sculpted face and the seven beards on it, 4N *Faces*;
        // v2: the beards' soft edges, one ring of cells more each.)
        // (The hair's pieces, one per style and bare, 4N *Hair*: each
        // within its file's budget, `rider_split`.)
        // (4S F4: with the swinging locks' joints below each piece, and
        // the fringe.)
        let below = |n: &str| -> Vec<usize> {
            let i = m.node(n).unwrap();
            (0..m.nodes.len()).filter(|j| m.is_below(*j, i)).collect()
        };
        let hair: usize = crate::hair::PIECES
            .iter()
            .chain(HAIR_BARE.iter().map(|(_, b)| b))
            .chain([&opt::HAIR_FRINGE, &opt::HAIR_FRINGE_BARE])
            .map(|n| triangles(&m, &below(n)))
            .sum::<usize>()
            // (The face shapes after Classic, 4N Q35 (b): their faces and
            // facial hair, each in its own file.)
            + all_face_nodes()
                .skip(1)
                .flat_map(|f| [f.features].into_iter().chain(f.beards).chain(f.moustaches))
                // (And the cycling glasses, 4C: one pair is worn.)
                .chain(opt::GLASSES_PAIRS)
                .map(|n| triangles(&m, &[m.node(n).unwrap()]))
                .sum::<usize>();
        // (v-next: the two free hats, about 1 900 more; one helmet is
        // worn at a time, so a look's own budget is `rider_split`'s.)
        assert!(
            m.triangles() - hair < 24_000,
            "all variants: {} ({hair} of them hair)",
            m.triangles()
        );
        let low = build(Detail::Low);
        let low_tris = triangles(&low, &base_only(&low));
        assert!(low_tris * 2 < tris, "far LOD {low_tris} vs {tris}");
        // Standing upright, about 1.78 m tall from the soles (pelvis at the
        // hips), the base helmet on.
        let sole = -(body::THIGH + body::SHIN) + body::CLEAT[1];
        let top = shown
            .iter()
            .flat_map(|&i| {
                let w = m.world(i);
                m.nodes[i].primitives.iter().flat_map(move |p| {
                    p.positions
                        .iter()
                        .map(move |q| w.transform_point3(Vec3::from(*q)).y)
                })
            })
            .fold(f32::MIN, f32::max);
        let height = top - sole;
        assert!((1.7..1.9).contains(&height), "{height}");
    }

    /// Every variant names existing nodes of its slot; every optional node
    /// exists in both levels of detail; a slot's variant replaces its base
    /// item; the TT helmet's visor replaces the glasses.
    #[test]
    fn variants_and_the_visible_nodes_of_a_look() {
        for detail in [Detail::High, Detail::Low] {
            let m = build(detail);
            // (The face shapes after Classic are the near model's only,
            // 4N Q35 (b): the far head stays plain.)
            let near_only: Vec<&str> = all_face_nodes()
                .skip(1)
                .flat_map(|f| {
                    [f.features, f.jaw, f.liner]
                        .into_iter()
                        .chain(f.lines)
                        .chain(f.beards)
                        .chain(f.moustaches)
                })
                .collect();
            for n in optional() {
                if detail == Detail::Low && near_only.contains(&n) {
                    assert!(m.node(n).is_none(), "{n}");
                    continue;
                }
                assert!(m.node(n).is_some(), "{n} ({detail:?})");
            }
        }
        for v in VARIANTS {
            assert!(KIT_SLOTS.contains(&v.slot), "{}", v.id);
            // (The self-tinting lens tints the glasses worn: no node.)
            let nodeless = v.slot == ocw_core::glasses::LENS_SLOT;
            assert_eq!(v.nodes.is_empty(), nodeless, "{}", v.id);
            assert_eq!(variant(v.id), Some(v));
        }
        let base = base_visible();
        assert!(base.contains(&HELMET_ROAD) && base.contains(&opt::SHOE_ROAD[0]));
        assert!(base.contains(&opt::HAIR_CAP) && base.contains(&opt::GLASSES_SPORT));
        assert!(!base.contains(&CAP) && !base.contains(&KIT_BAND));
        let c = ocw_core::Character::default();
        let tt = visible(&c, &["helmet-tt", "shoes-race", "cap-cotton"]);
        assert!(tt.contains(&HELMET_AERO) && !tt.contains(&HELMET_ROAD));
        assert!(tt.contains(&opt::SHOE_RACE[1]) && !tt.contains(&opt::SHOE_ROAD[1]));
        // No cap under the TT helmet (its brim would cut the visor).
        assert!(!tt.contains(&CAP));
        let aero = visible(&c, &["helmet-aero-road", "cap-cotton"]);
        assert!(aero.contains(&CAP) && aero.contains(&opt::HELMET_AERO_ROAD));
        // The patterns are the gear shader's (T6): no band or sash nodes.
        assert!(!tt.contains(&KIT_BAND) && !tt.contains(&KIT_SASH));
        assert!(
            !tt.contains(&opt::GLASSES_SPORT),
            "the visor replaces the glasses"
        );
        // The character: bald, a full beard, round glasses.
        let ch = ocw_core::Character {
            hair: 5,
            beard: 4,
            glasses: 2,
            ..c
        };
        let v = visible(&ch, &[]);
        assert!(!v.iter().any(|n| n.starts_with("hair_")));
        assert!(v.contains(&opt::BEARD[3]) && v.contains(&opt::GLASSES_ROUND));
        // The cycling glasses replace the free ones, whatever they are;
        // under the visor none are drawn.
        for pair in &ocw_core::glasses::PAIRS {
            for free in 0..ocw_core::character::GLASSES.len() as u8 {
                let ch = ocw_core::Character { glasses: free, ..c };
                let glasses = |kit: &[&str]| -> Vec<&str> {
                    visible(&ch, kit)
                        .into_iter()
                        .filter(|n| n.starts_with("glasses"))
                        .collect()
                };
                assert_eq!(glasses(&[pair.model]), [pair.node]);
                assert_eq!(glasses(&[pair.model, "helmet-light"]), [pair.node]);
                assert!(glasses(&["helmet-tt", pair.model]).is_empty());
                assert_eq!(
                    glasses(&["helmet-tt", pair.model, HELMET_HIDDEN]),
                    [pair.node]
                );
            }
        }
        let none = ocw_core::Character { glasses: 0, ..c };
        assert!(!visible(&none, &[]).iter().any(|n| n.starts_with("glasses")));
    }

    /// The back pockets (spec §2.6): three pockets across the lower back,
    /// the anchors at their openings on the torso (model contract 15B) –
    /// left, centre, right seen from behind, in the pocket (between the
    /// jersey and the panel), +z out of the back; the pockets shown with
    /// every jersey but the skinsuit.
    #[test]
    fn the_jersey_has_three_back_pockets_with_anchors() {
        for detail in [Detail::High, Detail::Low] {
            let m = build(detail);
            let torso = m.node(TORSO).unwrap();
            let sides = jersey_sides(detail);
            let at: Vec<Vec3> = POCKET_ANCHORS
                .iter()
                .map(|n| {
                    let i = m.node(n).unwrap_or_else(|| panic!("{n} ({detail:?})"));
                    assert_eq!(m.nodes[i].parent, Some(torso), "{n}");
                    assert!(m.nodes[i].primitives.is_empty());
                    let w = m.world(i);
                    let out = w.transform_vector3(Vec3::Z);
                    let p = w.transform_point3(Vec3::ZERO);
                    assert!(out.z > 0.7, "{n}: {out}");
                    // Between the jersey and the panel, at the opening.
                    assert!(
                        p.z > shell_point(sides, p.y, 1.5 * std::f32::consts::PI, 0.0).z - 0.05
                    );
                    assert!(
                        above_hem(p) > 0.08 && above_hem(p) < pocket::TOP,
                        "{n}: {p}"
                    );
                    p
                })
                .collect();
            assert!(
                at[0].x < -0.05 && at[1].x.abs() < 1e-4 && at[2].x > 0.05,
                "{at:?}"
            );
            assert!(at.iter().all(|p| p.z > 0.1), "on the back: {at:?}");
            assert!(m.node(POCKETS).is_some() && m.node(POCKET_BAND).is_some());
        }
        let c = ocw_core::Character::default();
        assert!(visible(&c, &[]).contains(&POCKETS));
        assert!(visible(&c, &["jersey-aero"]).contains(&POCKETS));
        assert!(!visible(&c, &["skinsuit"]).contains(&POCKETS));
        assert!(
            !visible(&c, &[]).contains(&POCKET_BAND),
            "the renderer's choice"
        );
    }

    /// Every node knows its body region (T6: patterns and numbers).
    #[test]
    fn nodes_have_their_body_regions() {
        use ocw_core::kit::BodyRegion::*;
        let m = build(Detail::High);
        let at = |n: &str| body_region(&m, m.node(n).unwrap());
        assert_eq!(at(TORSO), Torso);
        assert_eq!(at(opt::SUIT_PELVIS), Torso);
        assert_eq!(at(opt::SLEEVE_LONG[0]), Arm);
        assert_eq!(at(opt::SUIT_THIGH[1]), Leg);
        assert_eq!(at(opt::TIGHTS_SHIN[0]), Leg);
        assert_eq!(at(HELMET_ROAD), Head);
        assert_eq!(at(opt::GLOVE_GEL[1]), Hand);
        assert_eq!(at(opt::SHOE_RACE[0]), Foot);
        assert_eq!(at("rider"), Torso);
    }

    /// The shape widens the torso and limbs, never the head, hands, feet
    /// (spec 4C, 4N); torso and pelvis alike, about the torso's pivot.
    #[test]
    fn the_body_shape_scales_torso_and_limbs_only() {
        use ocw_core::{BaseBody, BodyShape, Character};
        let m = build(Detail::High);
        let at = |n: &str| m.node(n).unwrap();
        let with = |shape| Character {
            shape,
            ..Character::default()
        };
        let normal = with(BodyShape::Normal);
        for n in [TORSO, PELVIS, THIGH[0], UPPER_ARM[1], SHIN[0]] {
            assert_eq!(girth(&m, at(n), &normal), Vec3::ONE, "{n}");
        }
        let fat = with(BodyShape::Fat);
        let (t, l) = BodyShape::Fat.girth();
        assert_eq!(girth(&m, at(TORSO), &fat), Vec3::new(t, 1.0, t));
        assert_eq!(girth(&m, at(PELVIS), &fat), girth(&m, at(TORSO), &fat));
        assert_eq!(
            girth(&m, at(opt::SLEEVE_LONG[0]), &fat),
            Vec3::new(l, 1.0, l)
        );
        let slim = with(BodyShape::Slim);
        assert_eq!(
            girth(&m, at(opt::TIGHTS_SHIN[1]), &slim).x,
            BodyShape::Slim.girth().1
        );
        // The pelvis's meshes grow about the torso's pivot, the torso's
        // about its own origin (the pivot): the bib keeps its place under
        // the jersey.
        assert_eq!(girth_centre(&m, at(TORSO)), Vec3::ZERO);
        assert!(girth_centre(&m, at(PELVIS)).distance(v(body::TORSO_PIVOT)) < 1e-6);
        assert!(girth_centre(&m, at(opt::SUIT_PELVIS)).distance(v(body::TORSO_PIVOT)) < 1e-6);
        let (sc, tr) = girth_transform(&m, at(PELVIS), &fat);
        let pivot = v(body::TORSO_PIVOT);
        assert!((sc * pivot + tr).distance(pivot) < 1e-6, "the pivot stays");
        assert_eq!(girth_transform(&m, at(HEAD), &fat), (Vec3::ONE, Vec3::ZERO));
        // The arms follow the shoulders' width.
        let arm = at(UPPER_ARM[1]);
        let x = m.nodes[arm].translation.x;
        assert_eq!(node_translation(&m, arm, &normal).x, x);
        assert!((node_translation(&m, arm, &fat).x - x * t).abs() < 1e-6);
        assert_eq!(
            node_translation(&m, at(HEAD), &fat),
            m.nodes[at(HEAD)].translation
        );
        // The base bodies: wider hips (thighs) and narrower arms on B.
        let b = Character {
            base: BaseBody::B,
            ..normal
        };
        assert!(girth(&m, at(THIGH[0]), &b).x > 1.0);
        assert!(girth(&m, at(UPPER_ARM[0]), &b).x < 1.0);
        // The hips' width is the figure's outline and spread (4S F2).
        assert!(node_translation(&m, at(THIGH[1]), &b).x > m.nodes[at(THIGH[1])].translation.x);
        assert!(node_translation(&m, arm, &b).x < x);
        assert_eq!(girth(&m, at(HAND[0]), &b), Vec3::splat(0.92));
        let strong = with(BodyShape::Obese);
        for n in [
            HEAD,
            HELMET_ROAD,
            opt::HAIR_CAP,
            HAND[0],
            opt::GLOVE_MITT[1],
            FOOT[0],
            opt::SHOE_ROAD[0],
            "rider",
        ] {
            assert_eq!(girth(&m, at(n), &strong), Vec3::ONE, "{n}");
        }
    }

    /// The face (2026-11-17; sculpted since 4N *Faces*, v7.09): on the
    /// near model's head a node with the face's skin, the eyes (white,
    /// iris, glint, lash line), the eyebrows and the ears in their paint
    /// slots, and under it the lips' two nodes (Q24) at the mouth's
    /// centre, the dark inside with the upper lip; the far model's head
    /// stays plain; the face is shown with every look and keeps its size
    /// on every body (the head is the same for every base body, shape,
    /// height and age: `girth` is 1), and so do the moustaches and
    /// beards fitted to it. The near facial hair carries its density as
    /// vertex colours, the far one is plain.
    #[test]
    fn the_rider_has_a_face() {
        let near = build(Detail::High);
        let far = build(Detail::Low);
        let i = near.node(FACE).expect("the face");
        assert_eq!(near.nodes[i].parent, near.node(HEAD));
        assert!(
            far.node(FACE)
                .is_some_and(|f| far.nodes[f].primitives.is_empty())
        );
        assert!(far.node(LIPS).is_none());
        let slots_of = |m: &Model, name: &str| -> Vec<String> {
            let n = m.node(name).unwrap_or_else(|| panic!("{name}"));
            let mut s: Vec<String> = m.nodes[n]
                .primitives
                .iter()
                .map(|p| m.materials[p.material].name.clone())
                .collect();
            s.sort();
            s
        };
        assert_eq!(
            slots_of(&near, FACE),
            ["eye", "eye_glint", "eye_white", "hair", "iris", "skin"]
        );
        let lips = near.node(LIPS).expect("the lips");
        let lower = near.node(LIP_LOWER).expect("the lower lip");
        assert_eq!(near.nodes[lips].parent, Some(i));
        assert_eq!(near.nodes[lower].parent, Some(lips));
        assert_eq!(slots_of(&near, LIPS), ["eye", "lips"]);
        assert_eq!(slots_of(&near, LIP_LOWER), ["lips"]);
        let mouth = Vec3::from(near.world(lips).translation) - skull_centre();
        assert!(mouth.distance(Vec3::from(face::MOUTH)) < 1e-3, "{mouth}");
        // One face shape shown with every look (4N Q35 (b)): its node,
        // and under it its lips, its blink lids (Q33 (b)), lines and jaw.
        for k in 0..ocw_core::character::FACES.len() as u8 {
            let f = face_nodes(k);
            assert!(optional().contains(&f.features));
            let c = ocw_core::Character {
                face: k,
                ..Default::default()
            };
            let shown = visible(&c, &[]);
            assert_eq!(
                all_face_nodes()
                    .filter(|g| shown.contains(&g.features))
                    .map(|g| g.features)
                    .collect::<Vec<_>>(),
                [f.features]
            );
            let i = near.node(f.features).unwrap();
            assert_eq!(near.nodes[i].parent, near.node(HEAD));
            assert_eq!(
                slots_of(&near, f.features),
                ["eye", "eye_glint", "eye_white", "hair", "iris", "skin"]
            );
            for (child, parent) in [
                (f.lips, f.features),
                (f.lip_lower, f.lips),
                (f.lids[0], f.features),
                (f.lids[1], f.features),
                (f.lines[0], f.features),
                (f.lines[1], f.features),
                (f.jaw, f.features),
            ] {
                let n = near.node(child).unwrap_or_else(|| panic!("{child}"));
                assert_eq!(near.nodes[n].parent, near.node(parent), "{child}");
            }
            for lid in f.lids {
                assert_eq!(slots_of(&near, lid), ["skin"]);
                let n = near.node(lid).unwrap();
                assert!(near.nodes[n].rotation.angle_between(Quat::IDENTITY) > 0.5);
                assert!(!optional().contains(&lid), "with its face");
            }
            for name in f.beards.iter().chain(&f.moustaches) {
                let n = near.node(name).unwrap_or_else(|| panic!("{name}"));
                assert_eq!(near.nodes[n].parent, near.node(HEAD));
                assert!(optional().contains(name));
            }
            if k > 0 {
                assert!(far.node(f.features).is_none(), "the far head stays plain");
            }
        }
        assert!(base_nodes("helmet").iter().all(|n| *n != FACE));
        let facial: Vec<&str> = opt::BEARD.iter().chain(&opt::MOUSTACHE).copied().collect();
        for name in &facial {
            assert_eq!(slots_of(&near, name), ["facial_hair"], "{name}");
            let n = near.node(name).unwrap();
            let p = &near.nodes[n].primitives[0];
            assert_eq!(p.colors.len(), p.positions.len(), "{name}: the density");
            let f = far.node(name).unwrap();
            assert!(far.nodes[f].primitives.iter().all(|p| p.colors.is_empty()));
        }
        for c in [
            ocw_core::Character::default(),
            ocw_core::Character {
                age: ocw_core::Age::Seventies,
                base: ocw_core::BaseBody::B,
                shape: ocw_core::BodyShape::Obese,
                height_cm: 198,
                beard: 7,
                ..Default::default()
            },
            ocw_core::Character {
                base: ocw_core::BaseBody::C,
                shape: ocw_core::BodyShape::SuperSkinny,
                height_cm: 152,
                ..Default::default()
            },
        ] {
            for f in all_face_nodes() {
                for name in [f.features, f.lips, f.lip_lower, f.jaw]
                    .iter()
                    .chain(&f.lids)
                    .chain(&f.beards)
                    .chain(&f.moustaches)
                    .chain(&f.lines)
                {
                    let n = near.node(name).unwrap();
                    assert_eq!(girth(&near, n, &c), Vec3::ONE, "{name} keeps its size");
                }
            }
        }
    }

    /// The vertices of node `name` in rest-pose model coordinates (`slot`:
    /// only that material's).
    fn node_points(m: &Model, name: &str, slot: Option<&str>) -> Vec<Vec3> {
        let i = m.node(name).unwrap_or_else(|| panic!("{name}"));
        let w = m.world(i);
        m.nodes[i]
            .primitives
            .iter()
            .filter(|p| slot.is_none_or(|s| m.materials[p.material].name == s))
            .flat_map(|p| {
                p.positions
                    .iter()
                    .map(move |v| w.transform_point3(Vec3::from(*v)))
            })
            .collect()
    }

    /// The distance from `p` to the polyline `path`.
    fn polyline_distance(p: Vec3, path: &[Vec3]) -> f32 {
        path.windows(2)
            .map(|w| {
                let d = w[1] - w[0];
                let t = ((p - w[0]).dot(d) / d.length_squared()).clamp(0.0, 1.0);
                (w[0] + d * t).distance(p)
            })
            .fold(f32::MAX, f32::min)
    }

    /// The far model's chin-strap beard lies on the jaw line (bug
    /// 2026-11-26, 4N *Fixed (v6.40)*: it read as a thin arc 1 – 2 cm out
    /// of the far head): the band is the tube of [`CHIN_STRAP`]'s radius
    /// round [`chin_strap_path`], and along its whole length the centre
    /// line lies between 1.5 mm in and 2.5 mm out of the far head's skin,
    /// so more than half the band is in the skin. (The near model's
    /// follows the sculpted face's jaw: `crate::faces`.)
    #[test]
    fn the_far_chin_strap_lies_on_the_jaw_line() {
        let skull = skull_centre();
        let o = skull + Vec3::new(0.0, -0.05, -0.015);
        let (radius, offset) = CHIN_STRAP;
        assert!(offset < radius / 2.0);
        let m = build(Detail::Low);
        let path = chin_strap_path(Detail::Low);
        let band = node_points(&m, opt::BEARD[5], None);
        assert!(!band.is_empty());
        for p in &band {
            let d = polyline_distance(*p, &path);
            assert!(d < radius + 1e-4, "{d} off the line");
        }
        let skin = Skin::new(skull, Detail::Low, false);
        for w in path.windows(2) {
            for f in [0.0, 0.25, 0.5, 0.75, 1.0] {
                let p = w[0].lerp(w[1], f);
                let d = (p - o).normalize();
                let out = (p - o).length() - skin.reach(o, d);
                assert!(
                    (-0.0015..0.0025).contains(&out),
                    "{} mm out of the skin at {}",
                    out * 1e3,
                    p - skull
                );
            }
        }
        let mid = path[path.len() / 2];
        assert!(mid.x.abs() < 1e-4);
        assert!(mid.y < skull.y + face::MOUTH[1] - 0.02, "{}", mid - skull);
    }

    /// The lips open (Phase 4 Q24): the lower lip in its own node drops by
    /// [`lower_lip_offset`]; closed, its top edge meets the upper lip's
    /// lower edge (the same line), and fully open the gap between them is
    /// the drop, filled by the dark inside in the upper lip's node; the
    /// lower lip is a little fuller than the upper one.
    #[test]
    fn the_lips_open_in_their_own_nodes() {
        let near = build(Detail::High);
        let upper = node_points(&near, LIPS, Some("lips"));
        let lower = node_points(&near, LIP_LOWER, Some("lips"));
        let inside = node_points(&near, LIPS, Some("eye"));
        assert!(!upper.is_empty() && !lower.is_empty() && !inside.is_empty());
        let low_high = |pts: &[Vec3]| {
            (
                pts.iter().map(|p| p.y).fold(f32::MAX, f32::min),
                pts.iter().map(|p| p.y).fold(f32::MIN, f32::max),
            )
        };
        let (upper_low, upper_high) = low_high(&upper);
        let (lower_low, lower_high) = low_high(&lower);
        assert!((lower_high - upper_low).abs() < 0.002, "the lips meet");
        assert!(
            lower_high - lower_low > upper_high - upper_low,
            "a fuller lower lip"
        );
        let drop = lower_lip_offset(1.0);
        assert!(drop.y < -0.005 && drop.z > 0.0 && lower_lip_offset(0.0) == Vec3::ZERO);
        let (inside_low, inside_high) = low_high(&inside);
        assert!(inside_high <= upper_low + 0.0015 && inside_low < lower_high + drop.y);
    }

    /// Every hair style, moustache, beard, base body and age shows its
    /// own nodes (4N), which exist in both levels of detail.
    #[test]
    fn the_4n_character_shows_its_nodes() {
        use ocw_core::character::{Age, BEARDS, HAIR_STYLES, MOUSTACHES};
        use ocw_core::{BaseBody, Character};
        let c = Character::default();
        let low = build(Detail::Low);
        let mut styles = std::collections::BTreeSet::new();
        for h in 0..HAIR_STYLES.len() as u8 {
            let v = visible(&Character { hair: h, ..c }, &[]);
            let hair: Vec<&str> = v
                .iter()
                .copied()
                .filter(|n| n.starts_with("hair_"))
                .collect();
            assert_eq!(hair, hair_nodes(h), "{}", HAIR_STYLES[h as usize]);
            for n in &hair {
                assert!(low.node(n).is_some(), "{n}");
            }
            assert!(
                styles.insert(hair),
                "{} is its own",
                HAIR_STYLES[h as usize]
            );
        }
        for (i, name) in MOUSTACHES.iter().enumerate().skip(1) {
            let v = visible(
                &Character {
                    moustache: i as u8,
                    ..c
                },
                &[],
            );
            assert!(v.contains(&opt::MOUSTACHE[i - 1]), "{name}");
        }
        for (i, name) in BEARDS.iter().enumerate().skip(1) {
            let v = visible(
                &Character {
                    beard: i as u8,
                    ..c
                },
                &[],
            );
            assert!(v.contains(&opt::BEARD[i - 1]), "{name}");
            assert!(!v.iter().any(|n| n.starts_with("moustache")));
        }
        assert!(!visible(&c, &[]).iter().any(|n| n.starts_with("beard")));
        for (k, b) in BaseBody::ALL.into_iter().enumerate() {
            let v = visible(&Character { base: b, ..c }, &[]);
            assert!(v.contains(&opt::SHOULDERS[k]), "{b:?}");
            assert_eq!(v.iter().filter(|n| n.starts_with("shoulders")).count(), 1);
            assert!(!v.iter().any(|n| n.starts_with("chest")), "{b:?}");
        }
        let face = |a: Age, k: u8| -> Vec<&str> {
            visible(
                &Character {
                    age: a,
                    face: k,
                    ..c
                },
                &[],
            )
            .into_iter()
            .filter(|n| n.starts_with("face_"))
            .collect()
        };
        for k in 0..ocw_core::character::FACES.len() as u8 {
            let f = face_nodes(k);
            assert_eq!(face(Age::Thirties, k), [f.features]);
            assert_eq!(face(Age::Forties, k), [f.features, f.lines[0]]);
            assert_eq!(face(Age::Seventies, k), [f.features, f.lines[1], f.jaw]);
            // Each shape's own beard and moustache (Q35 (b)).
            let v = visible(
                &Character {
                    face: k,
                    beard: 4,
                    moustache: 2,
                    ..c
                },
                &[],
            );
            assert!(
                v.contains(&f.beards[3]) && v.contains(&f.moustaches[1]),
                "{k}"
            );
            let facial = v
                .iter()
                .filter(|n| n.starts_with("beard") || n.starts_with("moustache"))
                .count();
            assert_eq!(facial, 2, "{k}: {v:?}");
        }
        assert_eq!(face_nodes(3).beards[3], "beard_full_round");
        assert_eq!(face_nodes(0).beards[3], opt::BEARD[3]);
        assert_eq!(face_nodes(9), face_nodes(0), "past the list: Classic");
    }

    /// The hands' gloves (spec §14 Phase 4, 4N, the hands): every hand
    /// shape has a palm, four fingers and a thumb with knuckle segments;
    /// the palm and the base joints are the glove's, the middle and outer
    /// joints `fingertip` (out of fingerless mitts and gel gloves, covered
    /// by full and winter gloves); every glove variant of the catalogue is
    /// one or the other; the near gloves no longer hide the hand (a cuff,
    /// the gel's pad), the far one stays a mitten.
    #[test]
    fn the_gloves_cover_or_expose_the_fingertips() {
        use hand::HandShape;
        let m = build(Detail::High);
        let mat = |slot: &str| m.material(slot).unwrap_or(usize::MAX);
        for shape in HandShape::ALL {
            for side in 0..2 {
                let i = m.node(hand::node(shape, side)).unwrap();
                let slots: Vec<usize> = m.nodes[i].primitives.iter().map(|p| p.material).collect();
                assert!(
                    slots.contains(&mat("glove")),
                    "{shape:?} {side}: the palm and base joints"
                );
                assert!(
                    slots.contains(&mat("fingertip")),
                    "{shape:?} {side}: the tips"
                );
                assert!(
                    slots
                        .iter()
                        .all(|s| *s == mat("glove") || *s == mat("fingertip"))
                );
                // Five digits of three (thumb: two) joints.
                assert_eq!(hand::fingers(shape, side).len(), 4);
                for f in hand::fingers(shape, side) {
                    assert_eq!(f.points.len(), 8, "base, middle and outer joints");
                    assert!(f.base_end > 0 && f.base_end < f.points.len() - 1);
                }
            }
        }
        let gloves: Vec<&Variant> = VARIANTS.iter().filter(|v| v.slot == "gloves").collect();
        assert!(gloves.len() >= 3);
        for v in gloves {
            let full = hand::covers_fingertips(&[v.id.to_string()]);
            assert_eq!(
                full,
                v.id == "gloves-full" || v.id == "gloves-winter",
                "{}",
                v.id
            );
        }
        assert!(
            !hand::covers_fingertips(&[]),
            "the base mitts are fingerless"
        );
        // The near glove nodes are cuffs now: small next to a hand shape.
        let tris = |n: &str| {
            let i = m.node(n).unwrap();
            m.nodes[i]
                .primitives
                .iter()
                .map(|p| p.triangles())
                .sum::<usize>()
        };
        let hand_tris = tris(hand::node(HandShape::Wrap, 0));
        for g in [
            opt::GLOVE_MITT_CUFF[0],
            opt::GLOVE_GEL_CUFF[1],
            opt::GLOVE_FULL_CUFF[0],
            opt::GLOVE_WINTER_CUFF[1],
        ] {
            assert!(tris(g) > 0 && tris(g) < hand_tris, "{g}");
        }
        let low = build(Detail::Low);
        let i = low.node(opt::GLOVE_MITT[0]).unwrap();
        assert!(
            low.nodes[i].primitives.iter().any(|p| p.triangles() > 20),
            "the far mitten"
        );
    }

    /// Regression (2026-11-28, the user: "whats the black cloth at the
    /// end of the arm? that does not look right" – a stiff tube on the
    /// hand, wider than the wrist, floating off the arm when the wrist
    /// bent): every glove's cuff rides on the forearm and hugs it – each
    /// vertex up the arm 1 – 6 mm over the forearm's skin, the rounded end
    /// within as much of the wrist, never into the skin; short (the winter
    /// glove longer); in the gloves' body region; for every glove, both
    /// sides, posed on every bike's grips (a cuff on the forearm keeps
    /// its fit whatever the wrist does) and for every build (it takes the
    /// forearm's girth).
    #[test]
    fn the_glove_cuffs_hug_the_forearm_in_every_pose() {
        use crate::pose::{BodyFit, PoseParams, RiderRig};
        let m = build(Detail::High);
        let rig = RiderRig::from_model(&m).unwrap();
        let cuffs = [
            (opt::GLOVE_MITT_CUFF, glove::MITT),
            (opt::GLOVE_GEL_CUFF, glove::GEL),
            (opt::GLOVE_FULL_CUFF, glove::FULL),
            (opt::GLOVE_WINTER_CUFF, glove::WINTER),
        ];
        // Each glove variant shows its cuffs.
        for (id, names) in [
            ("gloves-gel", opt::GLOVE_GEL_CUFF),
            ("gloves-full", opt::GLOVE_FULL_CUFF),
            ("gloves-winter", opt::GLOVE_WINTER_CUFF),
        ] {
            let v = variant(id).unwrap();
            assert!(names.iter().all(|n| v.nodes.contains(n)), "{id}");
        }
        assert!(
            opt::GLOVE_MITT_CUFF
                .iter()
                .all(|n| base_nodes("gloves").contains(n))
        );
        let mut worst = (f32::MAX, 0.0f32);
        let mut check = |m: &Model, what: &str, limb: f32| {
            for s in 0..2 {
                let fore = m.node(FOREARM[s]).unwrap();
                let hand_i = m.node(HAND[s]).unwrap();
                let fw = m.world(fore);
                // The forearm's axis (posed): elbow → wrist.
                let elbow = fw.transform_point3(Vec3::ZERO);
                let wrist = m.world(hand_i).transform_point3(Vec3::ZERO);
                let down = (wrist - elbow).normalize();
                for (names, c) in cuffs {
                    let i = m.node(names[s]).unwrap();
                    assert_eq!(m.nodes[i].parent, Some(fore), "{}", names[s]);
                    assert_eq!(
                        body_region(m, i),
                        ocw_core::kit::BodyRegion::Hand,
                        "{}",
                        names[s]
                    );
                    let w = m.world(i);
                    let mut top = f32::MIN;
                    for prim in &m.nodes[i].primitives {
                        for q in &prim.positions {
                            let q = w.transform_point3(Vec3::from(*q));
                            let d = (wrist - q).dot(down);
                            top = top.max(d);
                            let skin = limb * glove::forearm_radius(d.max(0.0));
                            let gap = if d >= 0.0 {
                                let radial = ((q - wrist) + down * d).length();
                                // The tab stands a little further out.
                                if c.tab && radial > skin + 0.0055 {
                                    continue;
                                }
                                radial - skin
                            } else {
                                q.distance(wrist) - skin
                            };
                            if d >= 0.0 {
                                worst.0 = worst.0.min(gap);
                            }
                            worst.1 = worst.1.max(gap);
                            assert!(
                                gap < 0.006 && (d < 0.0 || gap > 0.0004),
                                "{what} {}: {gap:.4} m off the forearm at {d:.3} m",
                                names[s]
                            );
                        }
                    }
                    let max_len = if c.tab { 0.06 } else { 0.03 };
                    assert!(
                        top > c.len && top < max_len,
                        "{what} {}: reaches {top:.3} m up the arm",
                        names[s]
                    );
                }
            }
        };
        check(&m, "rest", 1.0);
        for profile in ocw_core::ProfileId::ALL {
            let bike = crate::bikes::rig(profile);
            let body = BodyFit::new(&rig, &bike, 1.0);
            for params in [
                PoseParams::default(),
                PoseParams {
                    drops: 1.0,
                    tuck: 1.0,
                    ..Default::default()
                },
                PoseParams {
                    tops: 1.0,
                    stand: 1.0,
                    ..Default::default()
                },
                crate::anim::targets(crate::anim::Riding::Sprinting, 15.0, 0.0, bike.aero_bars),
            ] {
                let mut posed = m.clone();
                crate::pose::pose(&body.rider, &body.bike, &body.fit, &params).apply(&mut posed);
                check(&posed, &format!("{profile:?}"), 1.0);
            }
        }
        // Every build: the cuff takes the forearm's girth.
        for shape in ocw_core::BodyShape::ALL {
            let c = ocw_core::Character {
                shape,
                ..Default::default()
            };
            let fore = m.node(FOREARM[0]).unwrap();
            assert_eq!(
                girth(&m, m.node(opt::GLOVE_WINTER_CUFF[0]).unwrap(), &c),
                girth(&m, fore, &c),
                "{shape:?}"
            );
        }
        eprintln!("the cuffs {:.4} … {:.4} m over the skin", worst.0, worst.1);
    }

    /// Only the helmet off (spec 9.2.1 Q3, the portrait): a worn cap stays
    /// with the hair under it; without a cap the bare head as with
    /// HELMET_OFF; the glasses stay (no TT visor replaces them).
    #[test]
    fn only_the_helmet_off_keeps_the_cap() {
        let c = ocw_core::Character {
            glasses: 1,
            ..Default::default()
        };
        let capped = visible(&c, &["cap-cotton", HELMET_HIDDEN]);
        assert!(capped.contains(&CAP) && !capped.contains(&HELMET_ROAD));
        assert!(capped.iter().all(|n| !n.ends_with("_bare")));
        assert_eq!(visible(&c, &[HELMET_HIDDEN]), visible(&c, &[HELMET_OFF]));
        let tt = visible(&c, &["helmet-tt", "cap-cotton", HELMET_HIDDEN]);
        assert!(!tt.contains(&HELMET_AERO) && tt.contains(&CAP));
        assert!(tt.contains(&opt::GLASSES_SPORT));
        // The workshop's helmet off is unchanged: no cap either.
        assert!(!visible(&c, &["cap-cotton", HELMET_OFF]).contains(&CAP));
    }

    /// The helmet off (spec §14 Phase 4, 4N Q28): no helmet or cap shown,
    /// and every one of the 21 hair styles has its bare-head shape (fuller
    /// than under the helmet, no piece left out) as well as its shape under
    /// the helmet.
    #[test]
    fn every_hair_style_has_a_bare_head_shape() {
        let m = build(Detail::High);
        let size = |n: &str| {
            let i = m.node(n).unwrap_or_else(|| panic!("{n}"));
            let mut r = 0.0f32;
            let head = Vec3::from(m.world(m.nodes[i].parent.unwrap()).translation);
            let centre = skull_centre() - head;
            for p in &m.nodes[i].primitives {
                for v in &p.positions {
                    r = r.max((Vec3::from(*v) + m.nodes[i].translation - centre).length());
                }
            }
            r
        };
        for i in 0..ocw_core::character::HAIR_STYLES.len() as u8 {
            let c = ocw_core::Character {
                hair: i,
                ..Default::default()
            };
            let on = visible(&c, &[]);
            let off = visible(&c, &[HELMET_OFF]);
            assert!(
                on.contains(&HELMET_ROAD) && !off.contains(&HELMET_ROAD),
                "{i}"
            );
            assert!(!off.contains(&CAP));
            let under = hair_nodes(i);
            let bare = hair_nodes_bare(i);
            assert_eq!(under.len(), bare.len(), "style {i}: every piece bare");
            for (u, b) in under.iter().zip(&bare) {
                assert!(
                    on.contains(u) && !on.contains(b),
                    "{i}: {u} under the helmet"
                );
                assert!(off.contains(b) && !off.contains(u), "{i}: {b} bare");
                // (A tied style's tail or bun sits elsewhere bare: on the
                // crown, not below the helmet's rim.)
                let tied = [
                    opt::HAIR_TAIL,
                    opt::HAIR_TAIL_LOW,
                    opt::HAIR_BUN,
                    opt::HAIR_BUN_LOW,
                    opt::HAIR_BRAID,
                    opt::HAIR_BRAIDS,
                    opt::HAIR_LOCS,
                ];
                // (The long hair's ragged ends differ by a centimetre.)
                assert!(
                    tied.contains(u) || size(b) >= size(u) - 0.012,
                    "{b} as full as {u}: {} < {}",
                    size(b),
                    size(u)
                );
            }
        }
        // Under a helmet the afro is pressed flat on top; bare it stands
        // high.
        let top = |n: &str| {
            let i = m.node(n).unwrap();
            let w = m.world(i);
            m.nodes[i]
                .primitives
                .iter()
                .flat_map(|p| p.positions.iter())
                .map(|v| w.transform_point3(Vec3::from(*v)).y)
                .fold(f32::MIN, f32::max)
        };
        assert!(
            top("hair_afro_bare") > top(opt::HAIR_AFRO) + 0.02,
            "the afro unpressed"
        );
    }

    /// Bug 2026-12-19 ("socks should always be full and round, all the
    /// way up"): seen from any side, each sock – standard, tall, aero, on
    /// both legs, near and far model, every base body and the extreme
    /// shapes – is the outermost surface of the leg from its top edge
    /// down to the ankle, and its top edge runs round the leg at one
    /// height (no notch where the calf comes through at the back). The
    /// shin is one rigid node, so this holds in every pose (riding,
    /// pedalling, standing in the dressing room).
    #[test]
    fn socks_cover_the_calf_all_round_up_to_their_top() {
        use ocw_core::{BaseBody, BodyShape, Character};
        for detail in [Detail::High, Detail::Low] {
            let m = build(detail);
            for base in BaseBody::ALL {
                for shape in [BodyShape::Normal, BodyShape::SuperSkinny, BodyShape::Obese] {
                    let c = Character {
                        base,
                        shape,
                        ..Character::default()
                    };
                    for s in 0..2 {
                        socks_cover_one_leg(&m, &c, s, detail);
                    }
                }
            }
        }
    }

    fn socks_cover_one_leg(m: &Model, c: &ocw_core::Character, s: usize, detail: Detail) {
        // The triangles of `slot` on node `name`, in model space with the
        // character's girth.
        let tris = |name: &str, slot: &str| -> Vec<[Vec3; 3]> {
            let i = m.node(name).unwrap();
            let (k, t) = girth_transform(m, i, c);
            let w = m.world(i);
            m.nodes[i]
                .primitives
                .iter()
                .filter(|p| m.materials[p.material].name == slot)
                .flat_map(|p| {
                    p.indices.chunks(3).map(|f| {
                        [0, 1, 2].map(|j| {
                            w.transform_point3(Vec3::from(p.positions[f[j] as usize]) * k + t)
                        })
                    })
                })
                .collect()
        };
        let skin = tris(SHIN[s], "skin");
        let at = |n: &str| m.world(m.node(n).unwrap()).transform_point3(Vec3::ZERO);
        let (knee, ankle) = (at(SHIN[s]), at(FOOT[s]));
        let shin_len = knee.y - ankle.y;
        let socks = [
            ("standard", tris(SHIN[s], "sock"), 0.11),
            ("tall", tris(opt::SOCK_TALL[s], "sock"), 0.23),
            ("aero", tris(opt::SOCK_AERO[s], "sock_aero"), 0.23),
        ];
        let label =
            |name: &str| format!("{detail:?} {:?} {:?} leg {s} {name} sock", c.base, c.shape);
        for (name, sock, top) in socks {
            assert!(!sock.is_empty(), "{}", label(name));
            // The model's heights scale with the body's shin.
            let top = top * shin_len / body::SHIN;
            let steps = 72;
            let mut tops = Vec::new();
            for a in 0..steps {
                let th = a as f32 / steps as f32 * std::f32::consts::TAU;
                let d = Vec3::new(th.cos(), 0.0, th.sin());
                // From the shin's axis at height `y` out along `d`: the
                // sock covers there when it is hit beyond the skin.
                let covers = |y: f32| {
                    let o = knee.lerp(ankle, (knee.y - y) / shin_len);
                    let o = Vec3::new(o.x, y, o.z);
                    match (ray_last_hit(o, d, &sock), ray_last_hit(o, d, &skin)) {
                        (Some(k), Some(sk)) => k > sk + 0.0004,
                        (Some(_), None) => true,
                        _ => false,
                    }
                };
                // The sock's visible top at this angle: the highest place
                // (1 mm steps) it covers.
                let mut y = ankle.y + top + 0.01;
                while y > ankle.y && !covers(y) {
                    y -= 0.001;
                }
                tops.push(y - ankle.y);
                // Below it, down to the ankle, nothing comes through.
                let mut z = y - 0.001;
                while z > ankle.y + 0.03 {
                    assert!(
                        covers(z),
                        "{}: the leg comes through at {:.0} deg, {:.3} m above the ankle \
                         (the top at {:.3} m)",
                        label(name),
                        th.to_degrees(),
                        z - ankle.y,
                        y - ankle.y
                    );
                    z -= 0.002;
                }
            }
            let (lo, hi) = tops
                .iter()
                .fold((f32::INFINITY, 0.0f32), |(l, h), t| (l.min(*t), h.max(*t)));
            assert!(
                lo > top - 0.008 && hi - lo < 0.012,
                "{}: its top edge runs from {lo:.3} to {hi:.3} m above the ankle \
                 round the leg (made for {top:.3} m)",
                label(name)
            );
        }
    }
}
