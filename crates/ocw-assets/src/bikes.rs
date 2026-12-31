//! The generated low-poly bikes (spec §2.5, §8.2): one per physics
//! profile, built from a handful of real geometry numbers (stack, reach,
//! angles, chainstay, wheel size) so the silhouettes differ the way real
//! bikes do. Nodes: `bike` (frame, fork, drivetrain), `wheel_front`,
//! `wheel_rear` (spin about X), `crank` (with `pedal_l`, `pedal_r`),
//! `handlebar` (with the `grip_*` anchors), `saddle` (the sit-bone anchor)
//! and `lod1` (bike and a seated rider in a few meshes, for far away),
//! and one empty `hs_<slot>` anchor per part slot for the workshop's
//! hotspots (spec §14 Phase 4, 4B; [`HOTSPOT_SLOTS`]).
//!
//! Part variants (4B, 4I `model`): [`build_with`] builds a bike with some
//! of the [`VARIANTS`] fitted (wheels, tyres, groupset looks, cockpits,
//! saddles, pedals, bottle cages, lights, computer, bag). They change only
//! the looks: the wheel radius and the frame geometry stay the profile's,
//! so the rig (saddle, grips, cranks) does too.

use std::f32::consts::TAU;

use glam::{Quat, Vec2, Vec3};
use ocw_core::{BikeType, ProfileId};

use crate::finish::Finish;
use crate::mesh::{Cap, Parts, Ring, Shape};
use crate::model::{Model, Node};
use crate::pose::{self, BikeRig, Fit, PoseParams, RiderRig, bike_nodes::*};
use crate::rider;
use crate::steps::pause;

pub mod brakes;
mod cockpit;
pub mod derailleur;
pub mod drivetrain;
pub mod frame;
pub mod plate;
mod seat;
mod small;
pub mod surface;
pub mod wheel;

/// The level of detail a bike's parts are built at (spec 14 Phase 15, 15B
/// *Three levels*): the same curves with fewer sides and stations from
/// one level to the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Level {
    /// The workshop's stand and the nearest bikes on the road (below
    /// 12 m): what a rider looks at.
    Close,
    /// Every other bike below 40 m: a group of riders (the level the
    /// models had before the close one came).
    Group,
    /// Beyond 40 m: the bike and its rider in a few meshes (`lod1`).
    Far,
}

impl Level {
    pub const ALL: [Level; 3] = [Level::Close, Level::Group, Level::Far];

    /// The level a rider model's detail stands for (the bikes were built
    /// at two before).
    pub fn of(detail: rider::Detail) -> Self {
        match detail {
            rider::Detail::High => Level::Group,
            rider::Detail::Low => Level::Far,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Level::Close => "close",
            Level::Group => "group",
            Level::Far => "far",
        }
    }
}

/// Handlebars.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Bars {
    /// Road / gravel drop bar: centre-to-centre width, reach, drop, flare
    /// (how much wider the drops are).
    Drop {
        width: f32,
        reach: f32,
        drop: f32,
        flare: f32,
    },
    /// Time trial: base bar with extensions and arm pads.
    Aero,
    /// Mountain bike: wide flat bar with rise.
    Flat { width: f32, rise: f32 },
    /// City bike: a swept-back bar that rises and bends back to grips that
    /// run straight out (the folding bike; held like a flat bar).
    Swept { width: f32, rise: f32, sweep: f32 },
}

/// A wheel's build.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Wheel {
    Spoked(u32),
    ThreeSpoke,
    Disc,
}

/// The numbers a bike model is built from (m, degrees).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Design {
    /// Outer wheel radius (with the tyre).
    pub wheel_radius: f32,
    /// Tyre width.
    pub tyre: f32,
    /// Tread knobs (0 = slick).
    pub knobs: f32,
    /// Tan side walls.
    pub skinwall: bool,
    pub rim_depth: f32,
    pub rim_width: f32,
    pub front: Wheel,
    pub rear: Wheel,
    pub chainstay: f32,
    pub bb_drop: f32,
    pub seat_angle: f32,
    pub stack: f32,
    pub reach: f32,
    pub head_angle: f32,
    pub head_tube: f32,
    pub rake: f32,
    /// Main tube radius and depth ratio (aero tubes are deeper than wide).
    pub tube: f32,
    pub aero: f32,
    /// Where the top tube and the seat stays meet the seat tube (from the
    /// bottom bracket).
    pub top_tube_at: f32,
    pub stays_at: f32,
    pub stem: f32,
    /// Stem rise from horizontal (degrees).
    pub stem_rise: f32,
    pub spacers: f32,
    pub bars: Bars,
    pub suspension: bool,
    pub disc_brakes: bool,
    pub bottles: u8,
    pub crank: f32,
    /// Chainring radii (big, small).
    pub rings: (f32, Option<f32>),
    /// A small bag on the top tube.
    pub bag: bool,
    /// The folding city bike (2026-11-28, after the user's photo): one
    /// main tube with a fold hinge instead of top and down tube (step
    /// through), a tall handlepost, chrome fenders and a rear rack, a
    /// chainguard, one gear, a sprung saddle, platform pedals, a bell and
    /// a bottle dynamo.
    pub folding: bool,
}

/// The folding bike's seat tube length (from the bottom bracket): its long
/// seat post stands this far out of it.
pub const FOLDING_SEAT_TUBE: f32 = 0.44;

/// The node at the folding bike's frame hinge (the fold joint in the
/// middle of its main tube).
pub const FOLD_HINGE: &str = "fold_hinge";

/// The part slots of the workshop (spec §14 Phase 4, 4B), in list order:
/// every bike model has an anchor node [`hotspot_node`] for each.
pub const HOTSPOT_SLOTS: [&str; 17] = [
    "frame",
    "wheels",
    "tyres",
    "groupset",
    "crankset",
    "cassette",
    "chain",
    "cockpit",
    "bar_tape",
    "saddle",
    "seatpost",
    "pedals",
    "bottle_cages",
    "lights",
    "computer",
    "bag",
    "paint",
];

/// Name of the hotspot anchor of `slot` (`hs_<slot>`).
pub fn hotspot_node(slot: &str) -> String {
    format!("hs_{slot}")
}

/// A part variant of the generator: a look for one slot (the catalogue's
/// `model`, spec §14 Phase 4, 4I).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Variant {
    pub id: &'static str,
    /// One of [`HOTSPOT_SLOTS`].
    pub slot: &'static str,
    /// The bike types it is built for (others ignore it).
    pub fits: &'static [BikeType],
}

const fn var(id: &'static str, slot: &'static str, fits: &'static [BikeType]) -> Variant {
    Variant { id, slot, fits }
}

const R: BikeType = BikeType::Road;
const T: BikeType = BikeType::TimeTrial;
const G: BikeType = BikeType::Gravel;
const M: BikeType = BikeType::Mountain;
const F: BikeType = BikeType::Folding;

/// Every part variant the generator knows.
pub const VARIANTS: &[Variant] = &[
    var("wheel-alloy-training", "wheels", &[R, T]),
    var("wheel-alloy-performance", "wheels", &[R, T]),
    var("wheel-carbon-45", "wheels", &[R, T]),
    var("wheel-carbon-50", "wheels", &[R, T]),
    var("wheel-disc-tt", "wheels", &[T]),
    var("wheel-gravel-carbon", "wheels", &[G]),
    var("tyre-road-28-training", "tyres", &[R, T]),
    var("tyre-road-28", "tyres", &[R, T]),
    var("tyre-road-25-tt", "tyres", &[R, T]),
    var("tyre-gravel-40", "tyres", &[G]),
    var("tyre-mtb-xc", "tyres", &[M]),
    var("groupset-mech-11", "groupset", &[R, T]),
    var("groupset-mech", "groupset", &[R, T]),
    var("groupset-electronic", "groupset", &[R, T]),
    var("groupset-electronic-race", "groupset", &[R, T]),
    var("groupset-electronic-top", "groupset", &[R, T]),
    var("groupset-gravel-electronic", "groupset", &[G]),
    var("groupset-gravel-top", "groupset", &[G]),
    var("groupset-mtb", "groupset", &[M]),
    var("groupset-mtb-electronic", "groupset", &[M]),
    var("crank-power", "crankset", &[R, T, G]),
    var("cockpit-carbon", "cockpit", &[R]),
    var("cockpit-integrated", "cockpit", &[R]),
    var("cockpit-extensions", "cockpit", &[R]),
    var("bar-tape-tacky", "bar_tape", &[R, G]),
    var("saddle-short-nose", "saddle", &[R, T, G]),
    var("seatpost-carbon", "seatpost", &[R, G, M]),
    var("pedals-road-carbon", "pedals", &[R, T]),
    var("pedals-spd", "pedals", &[G, M]),
    var("cage-carbon", "bottle_cages", &[R, T, G, M]),
    var("lights-set", "lights", &[R, G, M]),
    var("computer-large", "computer", &[R, T, G, M, F]),
    var("bag-top-tube", "bag", &[R, G, M]),
    // The "newk it" bike (spec 14 Phase 15, *The "newk it" bike*; the
    // user's design, used with permission): its frameset (the aero frame
    // tuned to the photos, with its stock build and livery) and the livery
    // alone, a free paint for the road frames (`crate::livery`).
    var(crate::livery::FRAME_VARIANT, "frame", &[R]),
    var(crate::livery::PAINT_VARIANT, "paint", &[R]),
];

/// The variant called `id`.
pub fn variant(id: &str) -> Option<&'static Variant> {
    VARIANTS.iter().find(|v| v.id == id)
}

/// The cockpit look.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Cockpit {
    #[default]
    Stock,
    /// Carbon bar and stem (dark glossy).
    Carbon,
    /// A one-piece aero bar and stem.
    Integrated,
    /// Clip-on aero extensions on the drop bar.
    Extensions,
}

/// The bike's lamps (spec 14 Phase 9 Q3, changed 2026-11-19): every bike
/// carries a small white front lamp and a small red rear lamp; the light
/// set of the workshop (`lights-set`) replaces them with bigger ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Lamps {
    /// The default: a small commuter lamp under the stem, a small red LED
    /// high on the seat post below the saddle.
    #[default]
    Basic,
    /// The light set: a bigger front lamp beside the stem on the bar, a
    /// bigger rear lamp on the seat post.
    Set,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Pedals {
    #[default]
    Stock,
    RoadCarbon,
    Spd,
}

/// The finish of a gear set's cranks: each set has its own look, so that
/// two of them are never the same picture (spec 14 Phase 4, 4T stage 5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Cranks {
    #[default]
    Black,
    /// Grey anodised.
    Grey,
    /// Bright polished aluminium.
    Silver,
}

impl Kit {
    /// The slots of the crank arms, of their spider and of the rings.
    fn crank_slots(&self, folding: bool) -> [&'static str; 3] {
        let own = match self.cranks {
            _ if folding => "metal",
            Cranks::Black => "component",
            Cranks::Grey => "alloy",
            Cranks::Silver => "metal",
        };
        [
            if self.carbon_cranks { "carbon" } else { own },
            if folding { "component" } else { own },
            if self.black_rings {
                "component"
            } else {
                "metal"
            },
        ]
    }
}

/// The extras of a build beyond its [`Design`] (the default: stock).
#[derive(Debug, Clone, Copy, PartialEq)]
struct Kit {
    /// Gear and brake cable housings from the levers (mechanical).
    cables: bool,
    /// Electronic shifting: battery and a bigger derailleur motor.
    electronic: bool,
    carbon_cranks: bool,
    /// What the cranks and their spider are of, where not in carbon.
    cranks: Cranks,
    /// Black chainrings (the top gear sets).
    black_rings: bool,
    /// A power-meter spider on the crank.
    power: bool,
    cockpit: Cockpit,
    /// Bar-tape thickness factor.
    tape: f32,
    short_nose: bool,
    carbon_post: bool,
    pedals: Pedals,
    carbon_cages: bool,
    lights: Lamps,
    computer: bool,
    /// A stripe on the tyre walls (time-trial tyres).
    tyre_stripe: bool,
    /// The catalogue's top-tube bag (larger than the gravel bike's own).
    bag: bool,
    /// The "newk it" livery on the frame and fork (`crate::livery`).
    livery: bool,
    /// Its letters and panels on the rims (the "newk it" wheels).
    rim_livery: bool,
    /// Green anodised thru-axle ends and rotor lock rings.
    green: bool,
    /// Pink bar tape.
    tape_pink: bool,
    /// Black bottles.
    dark_bottles: bool,
    /// The "newk it" frameset's lines ([`frame::lines`]).
    newkit_frame: bool,
}

impl Default for Kit {
    fn default() -> Self {
        Self {
            cables: false,
            electronic: false,
            carbon_cranks: false,
            cranks: Cranks::Black,
            black_rings: false,
            power: false,
            cockpit: Cockpit::Stock,
            tape: 1.0,
            short_nose: false,
            carbon_post: false,
            pedals: Pedals::Stock,
            carbon_cages: false,
            lights: Lamps::Basic,
            computer: false,
            tyre_stripe: false,
            bag: false,
            livery: false,
            rim_livery: false,
            green: false,
            tape_pink: false,
            dark_bottles: false,
            newkit_frame: false,
        }
    }
}

/// The "newk it" frameset (spec 14 Phase 15, *The "newk it" bike*): the
/// aero frame's geometry (the profile's: the rig, the saddle and the
/// grips stay those of every road-aero bike) with the shape of the
/// user's bike – a top tube sloping further down to a lower seat
/// cluster, stays dropped low – and its stock build from the photos:
/// disc brakes, a one-piece aero bar and stem with hidden cables,
/// electronic shifting, 55 mm carbon rims with 24 spokes, black 28 mm
/// tyres, road pedals, a computer out front, two black bottles, pink
/// bar tape, green anodised axle ends and the livery. Parts fitted in
/// their slots replace the stock build's.
fn newkit_frame(d: &mut Design, k: &mut Kit) {
    d.top_tube_at = 0.45;
    d.stays_at = 0.33;
    d.disc_brakes = true;
    d.bottles = 2;
    (d.front, d.rear) = (Wheel::Spoked(24), Wheel::Spoked(24));
    (d.rim_depth, d.rim_width) = (0.055, 0.025);
    (d.tyre, d.knobs, d.skinwall) = (0.028, 0.0, false);
    k.electronic = true;
    k.cables = false;
    k.cockpit = Cockpit::Integrated;
    k.computer = true;
    k.pedals = Pedals::RoadCarbon;
    k.livery = true;
    k.rim_livery = true;
    k.green = true;
    k.tape_pink = true;
    k.dark_bottles = true;
    k.newkit_frame = true;
}

/// The design and extras of `profile`'s bike with `variants` fitted
/// (unknown ids, ids for other bike types and "stock" are ignored; the
/// last variant of a slot wins).
fn configure(profile: ProfileId, variants: &[&str]) -> (Design, Kit) {
    let mut d = design(profile);
    let mut k = Kit::default();
    let ty = profile.bike();
    let mut chosen: Vec<&Variant> = Vec::new();
    for id in variants {
        let Some(v) = variant(id) else { continue };
        if !v.fits.contains(&ty) {
            continue;
        }
        chosen.retain(|c| c.slot != v.slot);
        chosen.push(v);
    }
    // The frameset and the paint first: the parts in the other slots
    // replace the frameset's stock build.
    chosen.sort_by_key(|v| !matches!(v.slot, "frame" | "paint"));
    for v in chosen {
        match v.id {
            crate::livery::FRAME_VARIANT => newkit_frame(&mut d, &mut k),
            crate::livery::PAINT_VARIANT => k.livery = true,
            "wheel-alloy-training" => {
                (d.front, d.rear, d.rim_depth) = (Wheel::Spoked(24), Wheel::Spoked(24), 0.022);
                k.rim_livery = false;
            }
            "wheel-alloy-performance" => {
                (d.front, d.rear, d.rim_depth) = (Wheel::Spoked(20), Wheel::Spoked(20), 0.03);
                k.rim_livery = false;
            }
            "wheel-carbon-45" => {
                (d.front, d.rear, d.rim_depth) = (Wheel::Spoked(20), Wheel::Spoked(24), 0.045);
                k.rim_livery = false;
            }
            "wheel-carbon-50" => {
                (d.front, d.rear, d.rim_depth) = (Wheel::Spoked(18), Wheel::Spoked(21), 0.05);
                k.rim_livery = false;
            }
            "wheel-disc-tt" => {
                (d.front, d.rear, d.rim_depth) = (Wheel::Spoked(16), Wheel::Disc, 0.08);
                k.rim_livery = false;
            }
            "wheel-gravel-carbon" => {
                (d.front, d.rear, d.rim_depth, d.rim_width) =
                    (Wheel::Spoked(24), Wheel::Spoked(24), 0.032, 0.026);
                k.rim_livery = false;
            }
            "tyre-road-28-training" => (d.tyre, d.knobs, d.skinwall) = (0.028, 0.0, false),
            "tyre-road-28" => (d.tyre, d.knobs, d.skinwall) = (0.028, 0.0, true),
            "tyre-road-25-tt" => {
                (d.tyre, d.knobs, d.skinwall) = (0.025, 0.0, false);
                k.tyre_stripe = true;
            }
            "tyre-gravel-40" => (d.tyre, d.knobs, d.skinwall) = (0.04, 0.06, true),
            "tyre-mtb-xc" => (d.tyre, d.knobs, d.skinwall) = (0.057, 0.18, false),
            "groupset-mech-11" | "groupset-mech" | "groupset-mtb" => {
                k.cables = true;
                k.electronic = false;
                k.cranks = match v.id {
                    "groupset-mech-11" => Cranks::Silver,
                    "groupset-mech" => Cranks::Grey,
                    _ => Cranks::Black,
                };
            }
            "groupset-electronic" | "groupset-gravel-electronic" => k.electronic = true,
            "groupset-electronic-race" => {
                k.electronic = true;
                k.black_rings = true;
            }
            "groupset-electronic-top" | "groupset-gravel-top" | "groupset-mtb-electronic" => {
                k.electronic = true;
                k.carbon_cranks = true;
                k.black_rings = true;
            }
            "crank-power" => k.power = true,
            "cockpit-carbon" => k.cockpit = Cockpit::Carbon,
            "cockpit-integrated" => k.cockpit = Cockpit::Integrated,
            "cockpit-extensions" => k.cockpit = Cockpit::Extensions,
            // Black tape: on the "newk it" bike the choice against its
            // pink stock tape.
            "bar-tape-tacky" => {
                k.tape = 1.18;
                k.tape_pink = false;
            }
            "saddle-short-nose" => k.short_nose = true,
            "seatpost-carbon" => k.carbon_post = true,
            "pedals-road-carbon" => k.pedals = Pedals::RoadCarbon,
            "pedals-spd" => k.pedals = Pedals::Spd,
            "cage-carbon" => {
                k.carbon_cages = true;
                d.bottles = d.bottles.max(1);
            }
            "lights-set" => k.lights = Lamps::Set,
            "computer-large" => k.computer = true,
            "bag-top-tube" => k.bag = true,
            other => unreachable!("variant {other} has no look"),
        }
    }
    // The "newk it" frame painted another colour: its build without the
    // livery (`livery::with_paint`).
    if variants.contains(&crate::livery::PAINT_PLAIN) {
        k.livery = false;
    }
    (d, k)
}

/// The dimensions of the wheel the chosen parts put on the bike.
pub fn wheel_measures(profile: ProfileId, variants: &[&str]) -> wheel::Measures {
    wheel::Measures::new(&configure(profile, variants).0)
}

/// The design of a profile's bike.
pub fn design(p: ProfileId) -> Design {
    let road = Design {
        wheel_radius: 0.34,
        tyre: 0.027,
        knobs: 0.0,
        skinwall: false,
        rim_depth: 0.035,
        rim_width: 0.021,
        front: Wheel::Spoked(24),
        rear: Wheel::Spoked(24),
        chainstay: 0.405,
        bb_drop: 0.07,
        seat_angle: 73.5,
        stack: 0.565,
        reach: 0.385,
        head_angle: 73.0,
        head_tube: 0.15,
        rake: 0.045,
        tube: 0.017,
        aero: 1.2,
        top_tube_at: 0.5,
        stays_at: 0.47,
        stem: 0.11,
        stem_rise: 5.0,
        spacers: 0.02,
        bars: Bars::Drop {
            width: 0.42,
            reach: 0.08,
            drop: 0.125,
            flare: 0.0,
        },
        suspension: false,
        disc_brakes: false,
        bottles: 2,
        crank: 0.1725,
        rings: (0.105, Some(0.082)),
        bag: false,
        folding: false,
    };
    match p {
        ProfileId::Road => road,
        ProfileId::RoadAero => Design {
            rim_depth: 0.06,
            front: Wheel::Spoked(20),
            tube: 0.016,
            aero: 2.1,
            stays_at: 0.36,
            stack: 0.55,
            stem_rise: -4.0,
            spacers: 0.005,
            bottles: 1,
            ..road
        },
        ProfileId::RoadClimbing => Design {
            tyre: 0.025,
            rim_depth: 0.024,
            front: Wheel::Spoked(28),
            rear: Wheel::Spoked(28),
            tube: 0.0145,
            aero: 1.0,
            top_tube_at: 0.55,
            stays_at: 0.53,
            stack: 0.57,
            bars: Bars::Drop {
                width: 0.4,
                reach: 0.08,
                drop: 0.125,
                flare: 0.0,
            },
            bottles: 1,
            ..road
        },
        ProfileId::TimeTrial => Design {
            tyre: 0.024,
            rim_depth: 0.08,
            front: Wheel::ThreeSpoke,
            rear: Wheel::Disc,
            seat_angle: 78.0,
            stack: 0.5,
            reach: 0.43,
            head_tube: 0.11,
            tube: 0.017,
            aero: 2.7,
            top_tube_at: 0.5,
            stays_at: 0.34,
            stem: 0.09,
            stem_rise: -8.0,
            spacers: 0.0,
            bars: Bars::Aero,
            bottles: 0,
            rings: (0.11, Some(0.09)),
            ..road
        },
        ProfileId::Gravel => Design {
            wheel_radius: 0.35,
            tyre: 0.04,
            knobs: 0.12,
            skinwall: true,
            rim_depth: 0.025,
            rim_width: 0.025,
            front: Wheel::Spoked(28),
            rear: Wheel::Spoked(28),
            chainstay: 0.425,
            bb_drop: 0.072,
            seat_angle: 73.0,
            stack: 0.59,
            reach: 0.38,
            head_angle: 71.5,
            head_tube: 0.17,
            rake: 0.05,
            tube: 0.018,
            aero: 1.1,
            top_tube_at: 0.47,
            stays_at: 0.44,
            stem: 0.09,
            stem_rise: 8.0,
            spacers: 0.03,
            bars: Bars::Drop {
                width: 0.44,
                reach: 0.075,
                drop: 0.115,
                flare: 0.045,
            },
            disc_brakes: true,
            rings: (0.09, None),
            bag: true,
            ..road
        },
        ProfileId::Mountain => Design {
            wheel_radius: 0.37,
            tyre: 0.058,
            knobs: 0.3,
            rim_depth: 0.024,
            rim_width: 0.03,
            front: Wheel::Spoked(28),
            rear: Wheel::Spoked(28),
            chainstay: 0.435,
            bb_drop: 0.055,
            seat_angle: 74.5,
            stack: 0.62,
            reach: 0.44,
            head_angle: 66.0,
            head_tube: 0.11,
            rake: 0.044,
            tube: 0.021,
            aero: 1.15,
            top_tube_at: 0.4,
            stays_at: 0.38,
            stem: 0.05,
            stem_rise: 5.0,
            spacers: 0.02,
            bars: Bars::Flat {
                width: 0.76,
                rise: 0.02,
            },
            suspension: true,
            disc_brakes: true,
            bottles: 1,
            crank: 0.175,
            rings: (0.075, None),
            ..road
        },
        // The 20-inch folding bike of the user's photo (2026-11-28): small
        // wheels (20 × 1.75), the bottom bracket above the axles, slack and
        // upright, a tall handlepost leaning back, a swept-back city bar,
        // one chainring.
        ProfileId::Folding => Design {
            wheel_radius: 0.247,
            tyre: 0.044,
            knobs: 0.03,
            skinwall: false,
            rim_depth: 0.018,
            rim_width: 0.024,
            front: Wheel::Spoked(28),
            rear: Wheel::Spoked(28),
            chainstay: 0.43,
            bb_drop: -0.035,
            seat_angle: 70.0,
            stack: 0.42,
            reach: 0.38,
            head_angle: 70.0,
            head_tube: 0.17,
            rake: 0.035,
            tube: 0.019,
            aero: 1.0,
            top_tube_at: 0.12,
            stays_at: 0.4,
            stem: 0.06,
            stem_rise: 0.0,
            spacers: 0.22,
            bars: Bars::Swept {
                width: 0.58,
                rise: 0.08,
                sweep: 0.05,
            },
            bottles: 0,
            crank: 0.165,
            rings: (0.085, None),
            folding: true,
            ..road
        },
    }
}

/// Key points of a bike in model space (origin on the ground between the
/// wheels, −Z forward).
#[derive(Debug, Clone, Copy)]
pub struct Frame {
    pub bb: Vec3,
    pub rear_hub: Vec3,
    pub front_hub: Vec3,
    /// Along the seat tube, upwards.
    pub seat_dir: Vec3,
    pub head_top: Vec3,
    pub head_bottom: Vec3,
    /// Down the steering axis.
    pub steer_dir: Vec3,
    pub steerer_top: Vec3,
    pub bar_clamp: Vec3,
    pub saddle: Vec3,
}

impl Frame {
    pub fn new(d: &Design, rider: &RiderRig) -> Self {
        let rad = |deg: f32| deg.to_radians();
        let (sa, ha) = (rad(d.seat_angle), rad(d.head_angle));
        // In the bottom bracket's frame first.
        let seat_dir = Vec3::new(0.0, sa.sin(), sa.cos());
        let rear_hub = Vec3::new(0.0, d.bb_drop, d.chainstay);
        let head_top = Vec3::new(0.0, d.stack, -d.reach);
        let steer_dir = Vec3::new(0.0, -ha.sin(), -ha.cos());
        let head_bottom = head_top + steer_dir * d.head_tube;
        let normal = Vec3::new(0.0, ha.cos(), -ha.sin());
        let t = (head_bottom.y + normal.y * d.rake - d.bb_drop) / ha.sin();
        let front_hub = head_bottom + steer_dir * t + normal * d.rake;
        let shift = Vec3::new(
            0.0,
            d.wheel_radius - d.bb_drop,
            -0.5 * (rear_hub.z + front_hub.z),
        );
        let steerer_top = head_top - steer_dir * (d.spacers + 0.015);
        let rise = rad(d.stem_rise);
        let bar_clamp = steerer_top + Vec3::new(0.0, rise.sin(), -rise.cos()) * d.stem;
        let bb = shift;
        let mut f = Self {
            bb,
            rear_hub: rear_hub + shift,
            front_hub: front_hub + shift,
            seat_dir,
            head_top: head_top + shift,
            head_bottom: head_bottom + shift,
            steer_dir,
            steerer_top: steerer_top + shift,
            bar_clamp: bar_clamp + shift,
            saddle: bb + seat_dir * 0.7,
        };
        // Saddle height: the legs reach the pedals with the knee a little bent.
        let h = pose::bisect(0.45, 0.95, pose::EXTENSION_SEATED, |h| {
            let mut rig = rig_of(d, &f);
            rig.saddle = bb + seat_dir * h;
            pose::leg_extension(rider, &rig, rig.saddle + pose::HIP_ABOVE_SADDLE)
        });
        f.saddle = bb + seat_dir * h;
        f
    }

    /// Forward and up, at right angles to the steering axis: the side the
    /// fork offset (rake) puts the front axle on.
    pub fn rake_dir(&self) -> Vec3 {
        Vec3::new(0.0, -self.steer_dir.z, self.steer_dir.y).normalize()
    }

    /// The point of the steering axis nearest the front axle.
    pub fn steer_foot(&self) -> Vec3 {
        self.head_bottom + self.steer_dir * (self.front_hub - self.head_bottom).dot(self.steer_dir)
    }

    /// The fork offset: how far the front axle is ahead of the steering
    /// axis (signed: negative would be behind it).
    pub fn fork_offset(&self) -> f32 {
        (self.front_hub - self.steer_foot()).dot(self.rake_dir())
    }

    /// The trail: how far behind the tyre's contact patch the steering
    /// axis meets the ground (signed: positive when the patch trails it).
    pub fn trail(&self) -> f32 {
        let s = -self.head_bottom.y / self.steer_dir.y;
        let ground = self.head_bottom + self.steer_dir * s;
        // −Z is forward: the axis meets the ground ahead of the patch.
        self.front_hub.z - ground.z
    }

    /// The centre line of a rigid fork blade in the side view, from the
    /// crown (on the steering axis) to the dropout (the front axle): it
    /// runs down along the axis and bends forward towards the bottom, the
    /// way a raked fork does – never ahead of the straight line from the
    /// crown to the axle (that would bend it backwards at the dropout).
    pub fn fork_blade(&self) -> [Vec3; FORK_BLADE_POINTS] {
        let foot = self.steer_foot();
        let offset = self.fork_offset();
        let n = self.rake_dir();
        std::array::from_fn(|i| {
            let s = i as f32 / (FORK_BLADE_POINTS - 1) as f32;
            self.head_bottom.lerp(foot, s) + n * (offset * s.powf(FORK_BEND))
        })
    }
}

/// Points along a rigid fork blade ([`Frame::fork_blade`]).
pub const FORK_BLADE_POINTS: usize = 6;
/// How the rake is spread down the blade: offset × s^FORK_BEND (s from the
/// crown, 0, to the axle, 1) – above 1 the blade bends forward near the
/// dropout, as a real fork does.
pub const FORK_BEND: f32 = 1.6;

fn grips(d: &Design) -> ([Vec3; 2], [Vec3; 2], [Vec3; 2]) {
    let pair = |v: Vec3| [Vec3::new(-v.x, v.y, v.z), v];
    match d.bars {
        Bars::Drop {
            width,
            reach,
            drop,
            flare,
        } => (
            pair(Vec3::new(width * 0.5, 0.025, -reach - 0.005)),
            pair(Vec3::new(0.13, 0.005, 0.0)),
            pair(Vec3::new(width * 0.5 + flare, -drop, -0.03)),
        ),
        Bars::Aero => (
            pair(Vec3::new(0.05, 0.09, -0.3)),
            pair(Vec3::new(0.215, 0.0, -0.1)),
            pair(Vec3::new(0.215, 0.0, -0.1)),
        ),
        Bars::Flat { width, rise } => {
            let g = pair(Vec3::new(width * 0.5 - 0.07, rise, 0.022));
            (g, g, g)
        }
        Bars::Swept { width, rise, sweep } => {
            let (a, b, _) = swept_grip(width * 0.5, rise, sweep);
            let g = pair(a.lerp(b, 0.55));
            (g, g, g)
        }
    }
}

/// The anchors of a design (what [`BikeRig::from_model`] reads back).
fn rig_of(d: &Design, f: &Frame) -> BikeRig {
    let (hoods, tops, drops) = grips(d);
    let at = |g: [Vec3; 2]| g.map(|v| f.bar_clamp + v);
    BikeRig {
        saddle: f.saddle,
        hoods: at(hoods),
        tops: at(tops),
        drops: at(drops),
        crank: f.bb,
        crank_length: d.crank,
        pedal_x: [-PEDAL_X, PEDAL_X],
        wheel_radius: d.wheel_radius,
        tyre_crown: tyre_crown(d),
        wheelbase: f.rear_hub.z - f.front_hub.z,
        aero_bars: d.bars == Bars::Aero,
        bar_clamp: f.bar_clamp,
        hood_bodies: hood_bodies(d, f.bar_clamp),
    }
}

/// Pedal spindle offset from the frame's centre (Q-factor / 2 + pedal).
pub const PEDAL_X: f32 = 0.11;

/// Height above the ground contact of the line a leaning tyre rolls
/// about: the centre of curvature of the tread's cross section (half the
/// tyre width; knobs stretch the section radially, an ellipse of radius
/// b²/a at its crown).
fn tyre_crown(d: &Design) -> f32 {
    d.tyre * 0.5 / (1.0 + d.knobs)
}

/// The far model's wheel: a coarse tyre whose vertex points straight down
/// (the far wheels do not turn), a disc wheel's face.
fn wheel_far(p: &mut Parts, d: &Design, kind: Wheel, hub: Vec3) {
    let m = wheel::Measures::new(d);
    // One band for tyre and rim: the crown, the shoulder on both sides, the
    // rim's spoke bed. (The folding bike's tyres are coloured, hot pink
    // in its file; its bright rim is too thin to be seen that far.)
    let nose = match kind {
        Wheel::Disc => 0.020,
        _ if d.folding => m.bead,
        _ => m.rim_nose,
    };
    // The shoulder a leaning bike rides on: a leaning tyre touches the road
    // here too (`ocw_render::wheel_contact`).
    let shoulder = m.section(0.72, m.tread);
    let row = |x: f32, r: f32, n: Vec2| wheel::Row {
        x,
        r,
        n: n.normalize(),
    };
    const SEGS: u32 = 22;
    let s = p.slot(if d.folding { "tyre_colour" } else { "tyre" });
    for side in [-1.0f32, 1.0] {
        let mut rows = vec![
            row(0.0, m.radius, Vec2::Y),
            row(side * shoulder.x, shoulder.y, Vec2::new(side, 0.35)),
            row(0.0, nose, Vec2::new(side * 0.8, -0.6)),
        ];
        // The profile runs with its outside on the right.
        if side > 0.0 {
            rows.reverse();
        }
        wheel::turn_strip(s, hub, &rows, SEGS);
    }
    let s = p.slot("tyre");
    match kind {
        Wheel::Disc => {}
        // Its three blades, thin from the side the rider's friends see.
        Wheel::ThreeSpoke => {
            for k in 0..3 {
                let a = k as f32 / 3.0 * TAU;
                let e = Vec3::new(0.0, a.cos(), a.sin());
                let t = Vec3::new(0.0, -a.sin(), a.cos());
                let (r0, r1) = (0.0, nose + 0.01);
                let quad = [
                    hub + e * r0 + t * 0.026,
                    hub + e * r0 - t * 0.026,
                    hub + e * r1 - t * 0.024,
                    hub + e * r1 + t * 0.024,
                ];
                s.add_flat(&quad, &[[0, 1, 2], [0, 2, 3], [0, 2, 1], [0, 3, 2]]);
            }
        }
        Wheel::Spoked(_) => {
            let r = if d.disc_brakes { 0.024 } else { 0.018 };
            s.tube(hub - Vec3::X * 0.045, hub + Vec3::X * 0.045, r, r, 3, false);
        }
    }
}

/// The cockpit variants on a drop bar around the clamp `c` (half width
/// `hw`, reach `reach`): carbon tops, an integrated aero wing, clip-on
/// extensions.
fn drop_cockpit(p: &mut Parts, kit: &Kit, c: Vec3, hw: f32, reach: f32, sides: u32) {
    match kit.cockpit {
        Cockpit::Stock => {}
        Cockpit::Carbon => {
            // Bare carbon tops beside the clamp, a little thicker.
            for side in [-1.0f32, 1.0] {
                p.slot("carbon").tube(
                    c + Vec3::X * side * 0.025,
                    c + Vec3::X * side * (hw - 0.07),
                    0.0165,
                    0.015,
                    sides,
                    true,
                );
            }
        }
        Cockpit::Integrated => {
            // A flat aero wing over the tops, one piece with the stem.
            p.slot("carbon").cuboid(
                c + Vec3::new(0.0, 0.004, -0.008),
                Vec3::new(hw - 0.05, 0.009, 0.026),
                Quat::IDENTITY,
            );
            p.slot("carbon").cuboid(
                c + Vec3::new(0.0, -0.004, 0.05),
                Vec3::new(0.02, 0.018, 0.06),
                Quat::IDENTITY,
            );
        }
        Cockpit::Extensions => {
            for side in [-1.0f32, 1.0] {
                let s = |v: Vec3| c + Vec3::new(v.x * side, v.y, v.z);
                p.slot("component").tube(
                    s(Vec3::new(0.05, 0.0, 0.0)),
                    s(Vec3::new(0.05, 0.05, 0.0)),
                    0.008,
                    0.008,
                    sides,
                    false,
                );
                p.slot("carbon").sweep(
                    &[
                        s(Vec3::new(0.045, 0.05, 0.04)),
                        s(Vec3::new(0.04, 0.055, -reach - 0.2)),
                        s(Vec3::new(0.035, 0.08, -reach - 0.27)),
                    ],
                    &[0.011, 0.011, 0.011],
                    sides,
                    true,
                );
                p.slot("bar_tape").cuboid(
                    s(Vec3::new(0.05, 0.058, 0.0)),
                    Vec3::new(0.035, 0.007, 0.05),
                    Quat::IDENTITY,
                );
            }
        }
    }
}

/// The handlebar parts around the clamp `c`; returns nothing (anchors are
/// added by the caller).
fn bars(p: &mut Parts, d: &Design, kit: &Kit, c: Vec3, sides: u32, hi: bool) {
    match d.bars {
        Bars::Drop {
            width,
            reach,
            drop,
            flare,
        } => {
            let hw = width * 0.5;
            let (path, radii) = drop_bar_path(width, reach, drop, flare);
            let radii = radii.map(|r| r * kit.tape);
            let tape = if kit.tape_pink {
                crate::livery::TAPE_PINK
            } else {
                "bar_tape"
            };
            if hi {
                cockpit::group_drop(p, d, kit, c, tape);
                drop_cockpit(p, kit, c, hw, reach, sides);
                return;
            }
            for side in [-1.0f32, 1.0] {
                let pts: Vec<Vec3> = path
                    .iter()
                    .map(|v| c + Vec3::new(v.x * side, v.y, v.z))
                    .collect();
                p.slot(tape).sweep(&pts, &radii, sides, true);
            }
        }
        Bars::Aero => {
            for side in [-1.0f32, 1.0] {
                let s = |v: Vec3| c + Vec3::new(v.x * side, v.y, v.z);
                let pts: Vec<Vec3> = AERO_BASE.0.iter().map(|v| s(*v)).collect();
                p.pen(Finish::Own);
                p.slot("bar_tape").sweep(&pts, &AERO_BASE.1, sides, true);
                p.ink("bar_tape", Finish::Black);
                // Extension with a ski bend at the tip.
                let pts: Vec<Vec3> = AERO_EXT.0.iter().map(|v| s(*v)).collect();
                p.slot("component").sweep(&pts, &AERO_EXT.1, sides, true);
                // Arm pad on a riser.
                p.slot("component").tube(
                    s(Vec3::new(0.075, 0.0, 0.0)),
                    s(Vec3::new(0.075, 0.062, 0.0)),
                    0.009,
                    0.009,
                    sides,
                    false,
                );
                p.slot("bar_tape").cuboid(
                    s(Vec3::new(0.075, 0.07, 0.0)),
                    Vec3::new(0.04, 0.008, 0.055),
                    Quat::IDENTITY,
                );
                p.ink("bar_tape", Finish::Cloth);
                if hi {
                    p.slot("component").tube(
                        s(Vec3::new(0.218, 0.0, -0.13)),
                        s(Vec3::new(0.218, -0.01, -0.17)),
                        0.007,
                        0.006,
                        4,
                        true,
                    );
                }
            }
        }
        Bars::Swept { width, rise, sweep } => {
            let hw = width * 0.5;
            let (path, radii) = swept_bar_path(hw, rise, sweep);
            for side in [-1.0f32, 1.0] {
                let s = |v: Vec3| c + Vec3::new(v.x * side, v.y, v.z);
                let pts: Vec<Vec3> = path.iter().map(|v| s(*v)).collect();
                p.slot("chrome").sweep(&pts, &radii, sides, true);
                let (a, b, r) = swept_grip(hw, rise, sweep);
                p.slot("grip").tube(s(a), s(b), r, r, sides, true);
                if hi {
                    // The brake lever ahead of the grip.
                    p.slot("chrome").tube(
                        s(Vec3::new(hw - 0.14, rise + 0.006, sweep - 0.012)),
                        s(Vec3::new(hw - 0.06, rise - 0.004, sweep - 0.075)),
                        0.0045,
                        0.004,
                        4,
                        true,
                    );
                }
            }
            if hi {
                // The bell on the left, inside the grip.
                let at = c + Vec3::new(-(hw - 0.16), rise + 0.024, sweep - 0.005);
                p.slot("chrome").ellipsoid(
                    at,
                    Vec3::new(0.026, 0.016, 0.026),
                    Quat::IDENTITY,
                    4,
                    10,
                );
                p.slot("metal").tube(
                    at - Vec3::Y * 0.012,
                    at - Vec3::Y * 0.026,
                    0.006,
                    0.006,
                    6,
                    false,
                );
            }
        }
        Bars::Flat { width, rise } => {
            let hw = width * 0.5;
            let pts = [
                Vec3::new(-hw, rise, 0.025),
                Vec3::new(-0.16, rise, 0.008),
                Vec3::new(-0.06, 0.0, 0.0),
                Vec3::new(0.06, 0.0, 0.0),
                Vec3::new(0.16, rise, 0.008),
                Vec3::new(hw, rise, 0.025),
            ]
            .map(|v| c + v);
            p.slot("component").sweep(
                &pts,
                &[0.011, 0.0115, 0.0155, 0.0155, 0.0115, 0.011],
                sides,
                true,
            );
            p.pen(Finish::Own);
            for side in [-1.0f32, 1.0] {
                let s = |v: Vec3| c + Vec3::new(v.x * side, v.y, v.z);
                let (a, b, r) = flat_grip(hw, rise);
                p.slot("tyre").tube(s(a), s(b), r, r, sides, true);
                p.ink("tyre", Finish::Rubber);
                if hi {
                    p.slot("component").tube(
                        s(Vec3::new(hw - 0.15, rise + 0.01, 0.018)),
                        s(Vec3::new(hw - 0.09, rise + 0.005, -0.06)),
                        0.005,
                        0.004,
                        4,
                        true,
                    );
                }
            }
        }
    }
}

/// One side's drop bar centre line (right side, from the stem clamp) and
/// its radii (before the tape's thickness).
fn drop_bar_path(width: f32, reach: f32, drop: f32, flare: f32) -> ([Vec3; 8], [f32; 8]) {
    let hw = width * 0.5;
    (
        [
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(hw - 0.04, 0.0, 0.0),
            Vec3::new(hw, 0.0, -0.03),
            Vec3::new(hw + flare * 0.1, -0.006, -reach + 0.012),
            Vec3::new(hw + flare * 0.3, -0.032, -reach - 0.004),
            Vec3::new(hw + flare * 0.65, -drop * 0.62, -reach + 0.004),
            Vec3::new(hw + flare, -drop, -reach + 0.045),
            Vec3::new(hw + flare, -drop - 0.004, -reach + 0.12),
        ],
        [0.0155, 0.0135, 0.012, 0.012, 0.012, 0.012, 0.012, 0.012],
    )
}

/// A road lever's hood body on side `side` (±1): centre (from the stem
/// clamp), radii, rotation.
fn hood_body(hw: f32, reach: f32, flare: f32, side: f32) -> (Vec3, Vec3, Quat) {
    (
        Vec3::new(side * (hw + flare * 0.15), 0.014, -reach - 0.012),
        pose::HOOD_RADII,
        Quat::from_rotation_x(pose::HOOD_TILT),
    )
}

/// The hood bodies of a design's drop bar, left and right (bike frame,
/// from the stem clamp `c`; spec 14 Phase 4 Q31): `None` for other bars.
fn hood_bodies(d: &Design, c: Vec3) -> Option<[pose::HoodBody; 2]> {
    match d.bars {
        Bars::Drop {
            width,
            reach,
            flare,
            ..
        } => Some([-1.0f32, 1.0].map(|side| {
            let (h, radii, rotation) = hood_body(width * 0.5, reach, flare, side);
            pose::HoodBody {
                centre: c + h,
                rotation,
                radii,
            }
        })),
        _ => None,
    }
}

/// The brake lever blade's centre line under a drop bar's hood (right
/// side, from the stem clamp): from the hood's front down to its tip.
fn lever_path(hw: f32, reach: f32, drop: f32, flare: f32) -> [Vec3; 3] {
    let (hood, _, _) = hood_body(hw, reach, flare, 1.0);
    [
        hood + Vec3::new(0.0, 0.0, -0.03),
        Vec3::new(hw + flare * 0.4, -drop * 0.45, -reach - 0.03),
        Vec3::new(hw + flare * 0.7, -drop * 0.8, -reach + 0.0),
    ]
}

/// The TT base bar and extension (right side, from the clamp) with radii.
const AERO_BASE: ([Vec3; 4], [f32; 4]) = (
    [
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(0.16, 0.0, -0.01),
        Vec3::new(0.205, -0.005, -0.05),
        Vec3::new(0.218, 0.0, -0.13),
    ],
    [0.016, 0.014, 0.013, 0.013],
);
const AERO_EXT: ([Vec3; 3], [f32; 3]) = (
    [
        Vec3::new(0.06, 0.062, 0.05),
        Vec3::new(0.055, 0.07, -0.24),
        Vec3::new(0.05, 0.1, -0.33),
    ],
    [0.011, 0.011, 0.011],
);

/// A swept-back city bar's centre line (right side, from the stem clamp)
/// and its radii: out and up from the clamp, bending back to the grip.
fn swept_bar_path(hw: f32, rise: f32, sweep: f32) -> ([Vec3; 6], [f32; 6]) {
    (
        [
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(0.07, 0.004, -0.004),
            Vec3::new(0.13, rise * 0.55, 0.035),
            Vec3::new(hw - 0.15, rise * 0.95, sweep - 0.02),
            Vec3::new(hw - 0.12, rise, sweep),
            Vec3::new(hw, rise, sweep),
        ],
        [0.012, 0.0115, 0.011, 0.011, 0.011, 0.011],
    )
}

/// A swept-back bar's grip (right side): its ends and radius; it runs
/// straight out, so the hand wraps it as on a flat bar.
fn swept_grip(hw: f32, rise: f32, sweep: f32) -> (Vec3, Vec3, f32) {
    (
        Vec3::new(hw - 0.125, rise, sweep),
        Vec3::new(hw + 0.005, rise, sweep),
        0.017,
    )
}

/// A thin curved strip around `centre` in the side view (a fender, a
/// chainguard): radius `r`, from angle `a0` to `a1` (0 straight up,
/// positive towards the back, +Z), `hw` wide (half, along X) and `t`
/// thick (half, radially).
#[allow(clippy::too_many_arguments)]
fn arc_strip(s: &mut Shape, centre: Vec3, r: f32, a0: f32, a1: f32, hw: f32, t: f32, n: u32) {
    let rings: Vec<Ring> = (0..=n)
        .map(|i| {
            let a = a0 + (a1 - a0) * i as f32 / n as f32;
            let radial = Vec3::new(0.0, a.cos(), a.sin());
            let tangent = Vec3::new(0.0, -a.sin(), a.cos());
            Ring::ellipse(centre + radial * r, tangent, Vec3::X, hw, t)
        })
        .collect();
    s.loft(&rings, 6, false, Cap::Flat, Cap::Flat);
}

/// A flat bar's grip (right side): its ends and radius.
fn flat_grip(hw: f32, rise: f32) -> (Vec3, Vec3, f32) {
    (
        Vec3::new(hw - 0.13, rise, 0.022),
        Vec3::new(hw + 0.005, rise, 0.026),
        0.017,
    )
}

/// What the hands hold on `profile`'s bike (bike frame, its stock parts;
/// spec §14 Phase 4, 4N, the hands): the bars' and grips' centre lines
/// with their radii (the tape included), and the hoods' bodies (centre,
/// radii, rotation). The levers, lamps and pads are left out (a finger may
/// rest on a lever).
pub struct HeldBars {
    pub tubes: Vec<(Vec<Vec3>, Vec<f32>)>,
    pub hoods: Vec<(Vec3, Vec3, Quat)>,
    /// The brake levers' blades under the hoods (drop bars; left, right).
    pub levers: Vec<Vec<Vec3>>,
}

pub fn held_bars(profile: ProfileId) -> HeldBars {
    let rig = RiderRig::from_model(crate::shipped::rider_model()).expect("rider rig");
    let (d, kit) = configure(profile, &[]);
    let c = Frame::new(&design(profile), &rig).bar_clamp;
    let mut out = HeldBars {
        tubes: Vec::new(),
        hoods: Vec::new(),
        levers: Vec::new(),
    };
    for side in [-1.0f32, 1.0] {
        let s = |v: Vec3| c + Vec3::new(v.x * side, v.y, v.z);
        match d.bars {
            Bars::Drop {
                width,
                reach,
                drop,
                flare,
            } => {
                let (path, radii) = drop_bar_path(width, reach, drop, flare);
                out.tubes.push((
                    path.iter().map(|v| s(*v)).collect(),
                    radii.iter().map(|r| r * kit.tape).collect(),
                ));
                let (h, r, q) = hood_body(width * 0.5, reach, flare, side);
                out.hoods.push((c + h, r, q));
                out.levers.push(
                    lever_path(width * 0.5, reach, drop, flare)
                        .iter()
                        .map(|v| s(*v))
                        .collect(),
                );
            }
            Bars::Aero => {
                for (pts, radii) in [
                    (AERO_BASE.0.to_vec(), AERO_BASE.1.to_vec()),
                    (AERO_EXT.0.to_vec(), AERO_EXT.1.to_vec()),
                ] {
                    out.tubes.push((pts.iter().map(|v| s(*v)).collect(), radii));
                }
            }
            Bars::Flat { width, rise } => {
                let (a, b, r) = flat_grip(width * 0.5, rise);
                out.tubes.push((vec![s(a), s(b)], vec![r, r]));
            }
            Bars::Swept { width, rise, sweep } => {
                let (a, b, r) = swept_grip(width * 0.5, rise, sweep);
                out.tubes.push((vec![s(a), s(b)], vec![r, r]));
            }
        }
    }
    out
}

/// What the right hand can touch on `profile`'s bike as the close level
/// draws it: the tape or the grip, the hood, the levers, each with what
/// is wound over it (m).
#[cfg(test)]
pub(crate) fn drawn_grips(profile: ProfileId) -> Vec<(&'static str, surface::Tube, f32)> {
    let rig = RiderRig::from_model(crate::shipped::rider_model()).expect("rider rig");
    let (d, kit) = configure(profile, &[]);
    let c = Frame::new(&design(profile), &rig).bar_clamp;
    match d.bars {
        Bars::Drop { .. } => {
            let [blade, paddle] = cockpit::blades(c, &d, 1.0).unwrap();
            vec![
                (
                    "tape",
                    cockpit::drop_line(c, &d, 1.0, cockpit::tape_r(&kit)).unwrap(),
                    0.0,
                ),
                ("hood", cockpit::hood(c, &d, 1.0).unwrap(), 0.0),
                ("blade", blade, 0.0),
                ("paddle", paddle, 0.0),
            ]
        }
        Bars::Aero => {
            let base = cockpit::base_bar(c);
            let end = base.frame(1.0).0;
            vec![
                ("base", base, 0.0034),
                ("extension", cockpit::aero_extension(c, 1.0), 0.0033),
                ("lever", cockpit::base_lever(end), 0.0),
            ]
        }
        Bars::Flat { width, rise } => {
            let (a, b, _) = flat_grip(width * 0.5, rise);
            vec![
                (
                    "grip",
                    surface::Tube::bar(
                        c + a,
                        c + b,
                        Vec3::Y,
                        surface::round(cockpit::GRIP_R * 1e3),
                        0.0,
                    ),
                    0.0,
                ),
                ("lever", cockpit::flat_blade(c, rise, 1.0), 0.0),
            ]
        }
        Bars::Swept { width, rise, sweep } => {
            let (a, b, _) = swept_grip(width * 0.5, rise, sweep);
            vec![
                (
                    "grip",
                    surface::Tube::bar(
                        c + a,
                        c + b,
                        Vec3::Y,
                        surface::round(cockpit::GRIP_R * 1e3),
                        0.0,
                    ),
                    0.0,
                ),
                ("lever", cockpit::city_blade(c, &d, 1.0), 0.0),
            ]
        }
    }
}

/// The bike's fixed parts at `level`: frame, fork and what is mounted on
/// them (the bike's own node, and the far model's).
async fn bike_parts(
    p: &mut Parts,
    d: &Design,
    kit: &Kit,
    f: &Frame,
    shape: &frame::FrameShape,
    level: Level,
) {
    // The "newk it" livery's frame: the flake (spec 14 Phase 15).
    let frame_slot = if kit.livery {
        crate::livery::FLAKE
    } else {
        "frame"
    };
    let hi = level != Level::Far;
    let close = level == Level::Close;
    let sides = if hi { 8 } else { 4 };
    let cluster = f.bb + f.seat_dir * d.top_tube_at;
    frame::build(p, shape, d, kit, f, frame_slot, level);
    pause().await;
    // Steerer, spacers and stem (the folding bike: a tall chrome
    // handlepost with its own fold clamp).
    let post_slot = if d.folding { "chrome" } else { "component" };
    if d.folding {
        // The main tube's hinge with its quick-release lever.
        frame::hinge(p, shape, "frame", level);
    }
    if close {
        cockpit::stem(p, d, kit, f, shape);
        pause().await;
    } else {
        p.slot(post_slot).tube(
            f.head_top,
            f.steerer_top + f.steer_dir * -0.02,
            if d.folding { 0.016 } else { 0.018 },
            if d.folding { 0.016 } else { 0.018 },
            sides,
            true,
        );
        if d.folding {
            // The handlepost's fold clamp above the head tube, and the
            // main tube's hinge with its quick-release lever.
            let collar = f.head_top - f.steer_dir * 0.05;
            p.slot("chrome").tube(
                collar + f.steer_dir * 0.02,
                collar - f.steer_dir * 0.02,
                0.021,
                0.021,
                sides,
                true,
            );
        }
        let carbon_stem = hi && matches!(kit.cockpit, Cockpit::Carbon | Cockpit::Integrated);
        p.slot(if carbon_stem { "carbon" } else { post_slot }).tube(
            f.steerer_top - f.steer_dir * 0.005,
            f.bar_clamp,
            0.017,
            0.016,
            sides,
            true,
        );
    }
    // Seat post (near: in the saddle node, so that it moves with the
    // saddle when the rider's height sets another saddle height,
    // spec §14 Phase 4, 4C).
    let post_top = f.saddle - Vec3::Y * 0.035 + Vec3::Z * -0.025;
    if !hi {
        frame::seat_post(p, shape, f, post_top, post_slot, level);
    }
    // Drivetrain: chain runs, rear derailleur (the folding bike: one
    // sprocket, no derailleur, a chainguard over the ring).
    let derailleur = derailleur::derailleur(d, f);
    if close {
        drivetrain::fixed(p, d, kit, f, shape);
        pause().await;
        brakes::build(p, d, kit, f, shape, frame_slot);
        pause().await;
    } else {
        // Two rods from the ring's top and bottom to the cassette's middle
        // cog and to the lower pulley.
        let ring = d.rings.0;
        let (cog_x, sprocket) = wheel::chain_cog(d);
        let cog = f.rear_hub + Vec3::X * cog_x;
        let chain_x = Vec3::X * drivetrain::RING_X[0];
        let low = match &derailleur {
            None => cog - Vec3::Y * sprocket,
            Some(r) => Vec3::new(r.x, r.lower.y - 0.022, -r.lower.x),
        };
        for (y, to) in [(ring, cog + Vec3::Y * sprocket), (-ring, low)] {
            let from = f.bb + chain_x + Vec3::Y * y;
            let s = p.slot("metal");
            let first = s.positions.len();
            drivetrain::rod(s, from, to);
            s.finish_from(first, Finish::ChainRun, |v| v.distance(from));
        }
    }
    if d.folding {
        folding_extras(p, d, f, level);
    }
    if close && d.folding {
        let rack = folding_rack(d, f);
        small::folding_lamps(p, f, Vec3::new(0.0, rack.y - 0.035, rack.z + 0.012));
    } else if hi && d.folding {
        // The folding bike's lamps: a box lamp on the head tube's
        // front, the red reflector lamp at the end of the rack.
        let at = f.head_top.lerp(f.head_bottom, 0.45) + f.rake_dir() * 0.05;
        p.slot("chrome")
            .cuboid(at, Vec3::new(0.03, 0.022, 0.028), Quat::IDENTITY);
        p.slot("light_front").cuboid(
            at - Vec3::Z * 0.0285,
            Vec3::new(0.014, 0.011, 0.0015),
            Quat::IDENTITY,
        );
        let rack = folding_rack(d, f);
        let tail = Vec3::new(0.0, rack.y - 0.035, rack.z + 0.012);
        p.slot("component")
            .cuboid(tail, Vec3::new(0.035, 0.022, 0.01), Quat::IDENTITY);
        p.slot("light_rear").cuboid(
            tail + Vec3::Z * 0.0105,
            Vec3::new(0.014, 0.012, 0.0015),
            Quat::IDENTITY,
        );
    }
    if level == Level::Group {
        if let Some(r) = &derailleur {
            derailleur::group(p, kit, f, r);
        }
        if d.rings.1.is_some() {
            // The front derailleur's cage; its inner face is at the seat
            // tube.
            let turn = Quat::from_rotation_x(0.17);
            let (h, l) = (0.0095, 0.024);
            plate::plate(
                p.slot("metal"),
                plate::Place {
                    at: f.bb + Vec3::new(0.0505, d.rings.0 + 0.012, 0.018),
                    right: turn * Vec3::NEG_Z,
                    up: turn * Vec3::Y,
                },
                &[
                    Vec2::new(-l, -h),
                    Vec2::new(l, -h),
                    Vec2::new(l, h),
                    Vec2::new(-l, h),
                ],
                &[],
                [-0.0065, 0.0065],
                [plate::Face::None, plate::Face::Sharp],
            );
        }
        // Brakes: callipers at the crown and the stay bridge, or discs.
        if d.disc_brakes {
            p.slot("component").cuboid(
                f.front_hub + Vec3::new(-0.06, 0.06, 0.04),
                Vec3::new(0.012, 0.025, 0.02),
                Quat::IDENTITY,
            );
            // Over the left chain stay, on the rotor's front edge.
            p.slot("component").cuboid(
                f.rear_hub + Vec3::new(-0.058, 0.046, -0.058),
                Vec3::new(0.012, 0.014, 0.024),
                Quat::from_rotation_x(-0.2),
            );
        } else if d.bars != Bars::Aero {
            // On the crown's front, and behind the seat stays.
            p.slot("component").cuboid(
                shape.head[0]
                    + f.steer_dir * 0.018
                    + f.rake_dir() * (shape.lines.fork[0].f + 0.010),
                Vec3::new(0.030, 0.012, 0.010),
                Quat::from_rotation_arc(Vec3::NEG_Y, f.steer_dir),
            );
            let [l, r] = shape.seat_stays().map(|t| t.frame(0.32));
            p.slot("component").cuboid(
                0.5 * (l.0 + r.0) - l.2 * (l.3.r + 0.009),
                Vec3::new(0.030, 0.012, 0.010),
                Quat::from_rotation_arc(Vec3::NEG_Y, l.1),
            );
        }
    }
    if hi {
        if kit.cables && close {
            cockpit::cables(p, f, shape);
        } else if kit.cables {
            // Housings from the levers along the down tube.
            p.pen(Finish::Own);
            for side in [-1.0f32, 1.0] {
                let x = Vec3::X * side * (shape.lines.down[1].a + 0.0015);
                p.slot("component").sweep(
                    &[
                        f.bar_clamp + Vec3::X * side * 0.06 + Vec3::new(0.0, -0.01, -0.05),
                        f.head_top + Vec3::X * side * 0.04 + Vec3::new(0.0, 0.0, -0.08),
                        f.head_bottom.lerp(f.bb, 0.15) + x,
                        f.head_bottom.lerp(f.bb, 0.8) + x,
                    ],
                    &[0.0025; 4],
                    4,
                    false,
                );
                p.ink("component", Finish::Housing);
            }
        }
        // No white down-tube panel: the paint shows (user, 2026-11-26).
        // Bottles.
        // Beside the tubes: a bottle's radius and the cage's room away.
        let beside = |t: &surface::Tube, s: f32, front: bool| {
            let (c, dir, y, sec) = t.frame(s);
            let (way, tube) = if front { (y, sec.f) } else { (-y, sec.r) };
            small::Spot {
                at: c + way * (tube + 0.041),
                dir,
                out: way,
                tube: 0.041,
            }
        };
        let mut spots = Vec::new();
        if d.bottles >= 1 {
            spots.push(beside(shape.down_tube(), 0.45, false));
        }
        if d.bottles >= 2 {
            let t = shape.seat_tube();
            spots.push(beside(t, (0.27 / t.length).min(0.6), true));
        }
        let bottle = if kit.dark_bottles {
            crate::livery::BOTTLE_BLACK
        } else {
            "bottle"
        };
        for spot in spots {
            if close {
                small::bottle(p, kit, &spot);
                continue;
            }
            let (c, dir) = (spot.at, spot.dir);
            p.slot(bottle)
                .tube(c - dir * 0.1, c + dir * 0.08, 0.036, 0.036, 10, true);
            p.slot("component")
                .tube(c + dir * 0.08, c + dir * 0.105, 0.018, 0.012, 6, true);
            if kit.carbon_cages {
                // The cage's arms along both sides of the bottle.
                for side in [-1.0f32, 1.0] {
                    let x = Vec3::X * side * 0.037;
                    p.slot("carbon").sweep(
                        &[
                            c - dir * 0.09 + x * 0.6,
                            c - dir * 0.02 + x,
                            c + dir * 0.06 + x,
                        ],
                        &[0.004; 3],
                        4,
                        true,
                    );
                }
            }
        }
        // On the top tube, behind the stem.
        let on_top = |s: f32, half: Vec3| {
            let t = shape.top_tube();
            let (c, dir, y, sec) = t.frame(s);
            (
                c + y * (sec.f + half.y - 0.001),
                Quat::from_rotation_arc(Vec3::NEG_Z, dir),
            )
        };
        if kit.bag {
            // A longer bag with a reflective strip along its top.
            let half = Vec3::new(0.032, 0.04, 0.095);
            if close {
                small::bag(p, shape, 0.76, half, true);
            } else {
                let (c, along) = on_top(0.76, half);
                p.pen(Finish::Own);
                p.slot("component").cuboid(c, half, along);
                p.ink("component", Finish::Cloth);
                p.slot("decal").cuboid(
                    c + along * Vec3::new(0.0, 0.041, 0.0),
                    Vec3::new(0.008, 0.002, 0.085),
                    along,
                );
            }
        } else if d.bag {
            let half = Vec3::new(0.028, 0.035, 0.07);
            if close {
                small::bag(p, shape, 0.80, half, false);
            } else {
                let (c, along) = on_top(0.80, half);
                p.pen(Finish::Own);
                p.slot("component").cuboid(c, half, along);
                p.ink("component", Finish::Cloth);
            }
        }
        // The post's back at the lamps.
        let behind = shape.lines.post.r;
        match kit.lights {
            _ if close => {
                if kit.lights == Lamps::Set || !d.folding {
                    small::rear_lamp(p, kit, f, shape, cluster, post_top);
                }
                if d.suspension {
                    seat::dropper(p, f, shape);
                }
            }
            Lamps::Set => {
                // The set's rear lamp on the seat post, facing back.
                let at = cluster.lerp(post_top, 0.45) + Vec3::Z * (behind + 0.012);
                p.slot("component")
                    .cuboid(at, Vec3::new(0.016, 0.03, 0.012), Quat::IDENTITY);
                p.slot("light_rear").cuboid(
                    at + Vec3::Z * 0.0125,
                    Vec3::new(0.012, 0.025, 0.002),
                    Quat::IDENTITY,
                );
            }
            Lamps::Basic if d.folding => {}
            Lamps::Basic => {
                // A small red LED high on the seat post, facing back.
                let at = cluster.lerp(post_top, 0.62) + Vec3::Z * (behind + 0.009);
                p.slot("component")
                    .cuboid(at, Vec3::new(0.011, 0.018, 0.009), Quat::IDENTITY);
                p.slot("light_rear").cuboid(
                    at + Vec3::Z * 0.0095,
                    Vec3::new(0.008, 0.014, 0.0015),
                    Quat::IDENTITY,
                );
            }
        }
    }
}

/// The saddle and its post at `level` (the saddle node's parts: they move
/// with the rider's saddle height).
fn saddle_parts(
    p: &mut Parts,
    d: &Design,
    kit: &Kit,
    f: &Frame,
    shape: &frame::FrameShape,
    level: Level,
) {
    if level == Level::Close {
        seat::build(p, d, kit, f, shape);
        return;
    }
    let s = f.saddle;
    let (back, nose) = seat::group(p, d, kit, f);
    let rail = -0.0365;
    p.pen(Finish::Polished);
    for x in [-0.022f32, 0.022] {
        p.slot("metal").tube(
            s + Vec3::new(x, rail, back - 0.040),
            s + Vec3::new(x * 0.8, rail + 0.006, nose + 0.055),
            0.0035,
            0.0035,
            4,
            false,
        );
    }
    if d.folding {
        // The two coil springs under the saddle's back.
        for x in [-0.05f32, 0.05] {
            p.slot("metal").tube(
                s + Vec3::new(x, -0.022, back - 0.025),
                s + Vec3::new(x * 0.6, -0.06, back - 0.045),
                0.011,
                0.009,
                8,
                true,
            );
        }
    }
    p.pen(Finish::Own);
    let post_top = f.saddle - Vec3::Y * 0.035 + Vec3::Z * -0.025;
    let slot = if kit.carbon_post {
        "carbon"
    } else if d.folding {
        "chrome"
    } else {
        "component"
    };
    frame::seat_post(p, shape, f, post_top, slot, level);
}

/// Builds the bike of `profile` with the rider (for the saddle height and
/// the far LOD) of `rider_lod0` / `rider_lod1`.
pub fn build(profile: ProfileId, rider_model: &Model, rider_low: &Model) -> Model {
    build_with(profile, rider_model, rider_low, &[])
}

/// [`build`] with the part `variants` fitted (ids of [`VARIANTS`];
/// unknown ones, ones for other bike types and "stock" are ignored, the
/// last one of a slot wins). The frame geometry and so the rig are the
/// profile's whatever is fitted.
pub fn build_with(
    profile: ProfileId,
    rider_model: &Model,
    rider_low: &Model,
    variants: &[&str],
) -> Model {
    let rig = RiderRig::from_model(rider_model).expect("rider rig");
    let (d, kit) = configure(profile, variants);
    let f = Frame::new(&design(profile), &rig);
    let mut m = Model::default();
    let root = m.add(Node::new(ROOT, None, Vec3::ZERO));
    let shape = frame::FrameShape::new(frame::lines(profile, kit.newkit_frame), &d, &f);
    for lod in [rider::Detail::High, rider::Detail::Low] {
        let hi = lod == rider::Detail::High;
        let mut p = Parts::new();
        crate::steps::finish(bike_parts(&mut p, &d, &kit, &f, &shape, Level::of(lod)));
        if hi {
            p.attach(&mut m, root);
        } else {
            // The far LOD: the parts so far plus wheels, bars, saddle, cranks
            // and a seated rider, all in one node.
            let lod1 = m.add(Node::new(LOD1, Some(root), Vec3::ZERO));
            for (hub, kind, rear) in [(f.front_hub, d.front, false), (f.rear_hub, d.rear, true)] {
                wheel::build(&mut p, &d, &kit, kind, hub, rear, Level::Far);
            }
            bars(&mut p, &d, &kit, f.bar_clamp, 3, false);
            p.slot("component").cuboid(
                f.saddle + Vec3::new(0.0, -0.01, -0.03),
                Vec3::new(0.05, 0.015, 0.13),
                Quat::IDENTITY,
            );
            let bike_rig = rig_of(&d, &f);
            let params = PoseParams {
                crank: 1.1,
                ..Default::default()
            };
            let low_rig = RiderRig::from_model(rider_low).expect("rider rig");
            let pose = pose::pose(&low_rig, &bike_rig, &Fit::new(&low_rig, &bike_rig), &params);
            for (s, side) in [(0usize, -1.0f32), (1, 1.0)] {
                let ped = bike_rig.pedal(s, params.crank);
                p.slot("component").tube(
                    f.bb + Vec3::X * side * 0.07,
                    ped - Vec3::X * side * 0.03,
                    0.01,
                    0.01,
                    3,
                    false,
                );
            }
            let mut posed = rider_low.clone();
            pose.apply(&mut posed);
            // The base kit and the default character (spec §14 Phase 4,
            // 4C): the optional nodes of other looks are left out.
            let shown = rider::base_visible();
            let skip: Vec<usize> = rider::optional()
                .into_iter()
                .filter(|n| !shown.contains(n))
                .filter_map(|n| posed.node(n))
                .collect();
            for (i, node) in posed.nodes.iter().enumerate() {
                if skip.iter().any(|&s| posed.is_below(i, s)) {
                    continue;
                }
                let w = posed.world(i);
                for prim in &node.primitives {
                    let shape = p.slot(
                        crate::slots::get(&posed.materials[prim.material].name)
                            .expect("slot")
                            .name,
                    );
                    let base = shape.positions.len() as u32;
                    shape.positions.extend(
                        prim.positions
                            .iter()
                            .map(|v| w.transform_point3(Vec3::from(*v))),
                    );
                    shape.normals.extend(
                        prim.normals
                            .iter()
                            .map(|n| w.transform_vector3(Vec3::from(*n)).normalize()),
                    );
                    shape.indices.extend(prim.indices.iter().map(|i| base + i));
                }
            }
            p.without_finishes().remap(far_slot).attach(&mut m, lod1);
        }
    }
    // Wheels.
    for (name, hub, kind, rear) in [
        (WHEEL_FRONT, f.front_hub, d.front, false),
        (WHEEL_REAR, f.rear_hub, d.rear, true),
    ] {
        let n = m.add(Node::new(name, Some(root), hub));
        let mut p = Parts::new();
        wheel::build(&mut p, &d, &kit, kind, hub, rear, Level::Group);
        p.attach(&mut m, n);
    }
    // The centre of curvature of the tread's cross section at the contact:
    // the knobs stretch it radially (an ellipse, radius b²/a there).
    m.add(Node::new(
        TYRE_CROWN,
        Some(root),
        Vec3::new(0.0, tyre_crown(&d), f.front_hub.z),
    ));
    // Cranks (rest: the right arm up) and pedals.
    let crank = m.add(Node::new(CRANK, Some(root), f.bb));
    let mut p = Parts::new();
    // The axle ends half a millimetre outside the arms' faces (0.075): in
    // one plane with them the two flicker through each other.
    p.slot("metal").tube(
        f.bb - Vec3::X * 0.0755,
        f.bb + Vec3::X * 0.0755,
        0.011,
        0.011,
        8,
        true,
    );
    drivetrain::group_rings(&mut p, &d, &kit, &f);
    if kit.power {
        // A power-meter spider between the rings and the arm.
        p.slot("carbon").annulus(
            f.bb + Vec3::X * 0.058,
            Vec3::X,
            0.02,
            d.rings.0 - 0.018,
            0.008,
            24,
        );
        p.slot("metal").cuboid(
            f.bb + Vec3::new(0.064, -0.035, 0.0),
            Vec3::new(0.004, 0.012, 0.01),
            Quat::IDENTITY,
        );
    }
    let [arm, ..] = kit.crank_slots(d.folding);
    if arm == "metal" {
        p.pen(Finish::Polished);
    }
    for side in [1.0f32, -1.0] {
        drivetrain::group_arm(p.slot(arm), f.bb, side, d.crank, kit.carbon_cranks);
    }
    p.attach(&mut m, crank);
    for (s, side) in [(0usize, -1.0f32), (1, 1.0)] {
        let at = pedal_at(&d, s);
        let n = m.add(Node::new(PEDAL[s], Some(crank), at));
        let mut p = Parts::new();
        let c = f.bb + at;
        p.slot("metal")
            .tube(c - Vec3::X * side * 0.04, c, 0.006, 0.006, 6, false);
        match kit.pedals {
            // The folding bike's wide platform pedals (pink, the photo).
            Pedals::Stock if d.folding => p.slot("grip").cuboid(
                c + Vec3::new(side * 0.006, -0.004, -0.004),
                Vec3::new(0.045, 0.013, 0.048),
                Quat::IDENTITY,
            ),
            Pedals::Stock => p.slot("component").cuboid(
                c + Vec3::new(side * 0.004, -0.009, -0.005),
                Vec3::new(0.035, 0.008, 0.045),
                Quat::IDENTITY,
            ),
            Pedals::RoadCarbon => {
                p.slot("carbon").cuboid(
                    c + Vec3::new(side * 0.006, -0.01, -0.006),
                    Vec3::new(0.04, 0.009, 0.05),
                    Quat::IDENTITY,
                );
                p.slot("metal").cuboid(
                    c + Vec3::new(side * 0.006, -0.001, -0.04),
                    Vec3::new(0.022, 0.003, 0.012),
                    Quat::IDENTITY,
                );
            }
            Pedals::Spd => {
                // Two-sided: a small cleat body above and below the spindle.
                for y in [-1.0f32, 1.0] {
                    p.slot("metal").cuboid(
                        c + Vec3::new(side * 0.004, y * 0.008, 0.0),
                        Vec3::new(0.03, 0.006, 0.035),
                        Quat::IDENTITY,
                    );
                }
            }
        }
        p.attach(&mut m, n);
    }
    // Handlebar with the grip anchors.
    let bar = m.add(Node::new(HANDLEBAR, Some(root), f.bar_clamp));
    let mut p = Parts::new();
    bars(
        &mut p,
        &d,
        &kit,
        f.bar_clamp,
        rider::Detail::High.sides(),
        true,
    );
    let c = f.bar_clamp;
    match kit.lights {
        Lamps::Set => {
            // The set's front lamp under the bar, beam forward.
            let at = c + Vec3::new(0.06, -0.035, -0.02);
            p.slot("component").tube(
                at + Vec3::Z * 0.03,
                at - Vec3::Z * 0.02,
                0.016,
                0.016,
                10,
                true,
            );
            p.slot("light_front")
                .annulus(at - Vec3::Z * 0.021, Vec3::Z, 0.0, 0.013, 0.002, 10);
            p.slot("component")
                .tube(c + Vec3::X * 0.06, at, 0.004, 0.004, 4, false);
        }
        // The folding bike's lamp is on its head tube.
        Lamps::Basic if d.folding => {}
        Lamps::Basic => {
            // A small commuter lamp hanging under the stem's face, beam
            // forward (clear of the bars, the computer and the TT's base
            // bar on every bike).
            let at = c + Vec3::new(0.0, -0.03, -0.022);
            p.slot("component").tube(
                at + Vec3::Z * 0.016,
                at - Vec3::Z * 0.012,
                0.0095,
                0.0095,
                8,
                true,
            );
            p.slot("light_front")
                .annulus(at - Vec3::Z * 0.0125, Vec3::Z, 0.0, 0.0078, 0.0015, 8);
            p.slot("component").tube(
                c + Vec3::new(0.0, -0.008, -0.014),
                at,
                0.003,
                0.003,
                4,
                false,
            );
        }
    }
    if kit.computer {
        // Head unit on an out-front mount.
        p.slot("component")
            .tube(c, c + Vec3::new(0.0, 0.01, -0.07), 0.006, 0.006, 6, true);
        let unit = c + Vec3::new(0.0, 0.024, -0.085);
        let tilt = Quat::from_rotation_x(0.25);
        p.slot("component")
            .cuboid(unit, Vec3::new(0.03, 0.009, 0.045), tilt);
        p.slot("lens").cuboid(
            unit + tilt * Vec3::new(0.0, 0.0095, 0.004),
            Vec3::new(0.025, 0.0012, 0.034),
            tilt,
        );
    }
    p.attach(&mut m, bar);
    let (hoods, tops, drops) = grips(&d);
    for (names, g) in [(HOODS, hoods), (TOPS, tops), (DROPS, drops)] {
        for s in 0..2 {
            m.add(Node::new(names[s], Some(bar), g[s]));
        }
    }
    // The hood bodies (Q31, the handshake grip): an empty per side, its
    // translation, rotation and scale the hood's centre, tilt and
    // semi-axes (from the clamp).
    if let Some(hoods) = hood_bodies(&d, Vec3::ZERO) {
        for (name, h) in HOOD_BODY.iter().zip(hoods) {
            let mut n = Node::new(name, Some(bar), h.centre);
            n.rotation = h.rotation;
            n.scale = h.radii;
            m.add(n);
        }
    }
    if d.bars == Bars::Aero {
        m.add(Node::new(
            "aero_pads",
            Some(bar),
            Vec3::new(0.0, 0.075, 0.0),
        ));
    }
    // Saddle (anchor = where the sit bones rest).
    let saddle = m.add(Node::new(SADDLE, Some(root), f.saddle));
    let mut p = Parts::new();
    saddle_parts(&mut p, &d, &kit, &f, &shape, Level::Group);
    p.attach(&mut m, saddle);
    // Hotspot anchors of the workshop (spec §14 Phase 4, 4B).
    for (slot, at) in hotspots(&d, &f) {
        m.add(Node::new(&hotspot_node(slot), Some(root), at));
    }
    // The folding bike's fold joint: where the frame hinges (a later fold
    // animation turns the front half about it).
    if d.folding {
        let (a, b) = folding_main_tube(&d, &f);
        m.add(Node::new(FOLD_HINGE, Some(root), a.lerp(b, 0.5)));
        // The file's frame colour is the bike's own default paint, the
        // sky blue of the photo (viewers and Blender show it; the game
        // paints the slot from the rider's bike as for every bike).
        if let Some(paint) = profile.default_paint() {
            for mat in m.materials.iter_mut().filter(|x| x.name == "frame") {
                mat.color = crate::model::srgb(paint.0);
            }
        }
    }
    m
}

/// Where pedal `s` (0 left, 1 right) hangs on the cranks (the right arm
/// up).
fn pedal_at(d: &Design, s: usize) -> Vec3 {
    let side = if s == 0 { -1.0 } else { 1.0 };
    Vec3::new(side * PEDAL_X, side * d.crank, 0.0)
}

/// The close level of [`build_with`]'s bike (spec 14 Phase 15, 15B *Three
/// levels*): the rig nodes that have one (empty, at their places) with a
/// `close_<node>` child each that holds the meshes shown instead of that
/// node's when the bike is close to the camera: the frame and what is
/// mounted on it ([`frame`], [`drivetrain`], [`brakes`]), the wheels
/// ([`wheel`]), the cranks and the pedals ([`small`]), the handlebar
/// ([`cockpit`]), the saddle on its post ([`seat`]). [`build_file`] hangs it into the file; the game builds a
/// fitted bike's only when it is first shown close.
pub fn build_close(profile: ProfileId, rider_model: &Model, variants: &[&str]) -> Model {
    crate::steps::finish(close_in_steps(profile, rider_model, variants, false))
}

/// [`build_close`] in steps of about a millisecond at most
/// ([`crate::steps`]): for the first look at a fitted bike during a ride,
/// where no frame may wait for the whole of it.
pub async fn build_close_in_steps(
    profile: ProfileId,
    rider_model: &Model,
    variants: &[&str],
) -> Model {
    close_in_steps(profile, rider_model, variants, true).await
}

/// `slowly`: the frame's nets step by step too (else at once, each on a
/// thread of its own where there are threads).
async fn close_in_steps(
    profile: ProfileId,
    rider_model: &Model,
    variants: &[&str],
    slowly: bool,
) -> Model {
    let rig = RiderRig::from_model(rider_model).expect("rider rig");
    let (d, kit) = configure(profile, variants);
    let f = Frame::new(&design(profile), &rig);
    let mut m = Model::default();
    let root = m.add(Node::new(ROOT, None, Vec3::ZERO));
    let hang = |m: &mut Model, node: usize, p: Parts| {
        let name = crate::model::close_name(&m.nodes[node].name);
        let c = m.add(Node::new(&name, Some(node), Vec3::ZERO));
        p.attach(m, c);
    };
    let shape = frame::FrameShape::new(frame::lines(profile, kit.newkit_frame), &d, &f);
    if slowly {
        frame::prepare(&shape).await;
    }
    pause().await;
    let mut p = Parts::new();
    bike_parts(&mut p, &d, &kit, &f, &shape, Level::Close).await;
    hang(&mut m, root, p);
    for (name, hub, kind, rear) in [
        (WHEEL_FRONT, f.front_hub, d.front, false),
        (WHEEL_REAR, f.rear_hub, d.rear, true),
    ] {
        let n = m.add(Node::new(name, Some(root), hub));
        pause().await;
        let mut p = Parts::new();
        wheel::build(&mut p, &d, &kit, kind, hub, rear, Level::Close);
        hang(&mut m, n, p);
    }
    let crank = m.add(Node::new(CRANK, Some(root), f.bb));
    pause().await;
    let mut p = Parts::new();
    drivetrain::crank(&mut p, &d, &kit, &f);
    hang(&mut m, crank, p);
    for (s, side) in [(0usize, -1.0f32), (1, 1.0)] {
        let at = pedal_at(&d, s);
        let n = m.add(Node::new(PEDAL[s], Some(crank), at));
        pause().await;
        let mut p = Parts::new();
        small::pedal(&mut p, &d, &kit, f.bb + at, side);
        hang(&mut m, n, p);
    }
    let bar = m.add(Node::new(HANDLEBAR, Some(root), f.bar_clamp));
    pause().await;
    let mut p = Parts::new();
    cockpit::build(&mut p, &d, &kit, &f, &shape);
    hang(&mut m, bar, p);
    let saddle = m.add(Node::new(SADDLE, Some(root), f.saddle));
    pause().await;
    let mut p = Parts::new();
    saddle_parts(&mut p, &d, &kit, &f, &shape, Level::Close);
    hang(&mut m, saddle, p);
    m
}

/// A part of a bike on its own, for the workshop's small pictures
/// ([`build_piece`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Piece {
    /// The front wheel, and the rear one where that is a disc.
    Wheels,
    /// The cranks with their rings, the cassette and the rear derailleur.
    Gears,
    /// The cranks with their rings.
    Crank,
    /// The bar with its levers and tape, on its stem.
    Bar,
    /// The saddle on its post.
    Saddle,
    /// The drive side's pedal.
    Pedal,
}

/// Only `piece` of [`build_close`]'s bike, at the close level, its meshes
/// on the rig's nodes ([`WHEEL_FRONT`], [`CRANK`], …; the derailleur and the
/// stem on [`ROOT`]): a small part of the whole bike's work.
pub fn build_piece(
    profile: ProfileId,
    rider_model: &Model,
    variants: &[&str],
    piece: Piece,
) -> Model {
    let rig = RiderRig::from_model(rider_model).expect("rider rig");
    let (d, kit) = configure(profile, variants);
    let f = Frame::new(&design(profile), &rig);
    let mut m = Model::default();
    let root = m.add(Node::new(ROOT, None, Vec3::ZERO));
    let shape = frame::FrameShape::new(frame::lines(profile, kit.newkit_frame), &d, &f);
    let put = |m: &mut Model, name: &str, at: Vec3, p: Parts| {
        let n = m.add(Node::new(name, Some(root), at));
        p.attach(m, n);
    };
    let mut p = Parts::new();
    match piece {
        Piece::Wheels => {
            wheel::build(&mut p, &d, &kit, d.front, f.front_hub, false, Level::Close);
            put(&mut m, WHEEL_FRONT, f.front_hub, p);
            if d.rear == Wheel::Disc {
                let mut p = Parts::new();
                wheel::build(&mut p, &d, &kit, d.rear, f.rear_hub, true, Level::Close);
                put(&mut m, WHEEL_REAR, f.rear_hub, p);
            }
        }
        Piece::Gears | Piece::Crank => {
            drivetrain::crank(&mut p, &d, &kit, &f);
            put(&mut m, CRANK, f.bb, p);
            if piece == Piece::Gears {
                let mut p = Parts::new();
                wheel::cogs_alone(&mut p, &d, f.rear_hub);
                put(&mut m, WHEEL_REAR, f.rear_hub, p);
                if let Some(r) = derailleur::derailleur(&d, &f) {
                    let mut p = Parts::new();
                    let way = drivetrain::chain(&d, &f);
                    derailleur::rear(&mut p, &kit, &f, &shape, &r, &way);
                    p.attach(&mut m, root);
                }
            }
        }
        Piece::Bar => {
            cockpit::build(&mut p, &d, &kit, &f, &shape);
            put(&mut m, HANDLEBAR, f.bar_clamp, p);
            let mut p = Parts::new();
            cockpit::stem(&mut p, &d, &kit, &f, &shape);
            p.attach(&mut m, root);
        }
        Piece::Saddle => {
            saddle_parts(&mut p, &d, &kit, &f, &shape, Level::Close);
            put(&mut m, SADDLE, f.saddle, p);
        }
        Piece::Pedal => {
            let at = pedal_at(&d, 1);
            small::pedal(&mut p, &d, &kit, f.bb + at, 1.0);
            put(&mut m, PEDAL[1], f.bb + at, p);
        }
    }
    m
}

/// The bike as its file holds it: [`build_with`]'s group and far levels
/// and, under the same rig nodes, the close level of [`build_close`].
pub fn build_file(
    profile: ProfileId,
    rider_model: &Model,
    rider_low: &Model,
    variants: &[&str],
) -> Model {
    let mut m = build_with(profile, rider_model, rider_low, variants);
    m.merge_close(&build_close(profile, rider_model, variants));
    m
}

/// Where the seat post leaves the frame: the top of the seat tube (the
/// folding bike's long one), or the cluster of top tube and seat tube.
fn seat_tube_top(d: &Design, f: &Frame) -> Vec3 {
    if d.folding {
        f.bb + f.seat_dir * FOLDING_SEAT_TUBE
    } else {
        f.bb + f.seat_dir * d.top_tube_at
    }
}

/// The folding bike's main tube: from low on the head tube down to low on
/// the seat tube (the fold hinge in its middle).
fn folding_main_tube(d: &Design, f: &Frame) -> (Vec3, Vec3) {
    (
        f.head_bottom.lerp(f.head_top, 0.3) - f.rake_dir() * 0.005,
        f.bb + f.seat_dir * d.top_tube_at,
    )
}

/// The back end of the folding bike's rear rack (centre, on the deck).
fn folding_rack(d: &Design, f: &Frame) -> Vec3 {
    Vec3::new(
        0.0,
        f.rear_hub.y + d.wheel_radius + 0.075,
        f.rear_hub.z + 0.16,
    )
}

/// The folding bike's fender arcs (`arc_strip` angles: 0 straight up,
/// positive towards the back). The front one sits behind the fork, over
/// the wheel's rear-upper quarter (user report 2026-12-12; it was turned
/// the wrong way, ahead of the wheel).
const FOLDING_FRONT_FENDER: (f32, f32) = (-0.45, 2.1);
const FOLDING_REAR_FENDER: (f32, f32) = (-1.05, 1.95);

/// The folding bike's fenders (chrome with a red stripe), its rear rack
/// (painted like the frame), the chainguard and the bottle dynamo (the
/// far level gets plain fenders and the rack's deck).
fn folding_extras(p: &mut Parts, d: &Design, f: &Frame, level: Level) {
    let hi = level != Level::Far;
    let close = level == Level::Close;
    use std::f32::consts::FRAC_PI_2;
    let r = d.wheel_radius + 0.02;
    let n = if hi { 18 } else { 6 };
    // Fenders: the front one from a short lip ahead of the fork crown back
    // over the wheel's rear-upper quarter to about 4 o'clock (as on the
    // photo), the rear one from the seat tube round to behind the axle.
    for (hub, (a0, a1)) in [
        (f.front_hub, FOLDING_FRONT_FENDER),
        (f.rear_hub, FOLDING_REAR_FENDER),
    ] {
        if close {
            small::mudguard(p.slot("chrome"), hub, r + 0.0018, [a0, a1], 0.0300, 0.0009);
            // The stripe down its middle.
            small::mudguard(
                p.slot("paint_red"),
                hub,
                r + 0.0035,
                [a0 + 0.08, a1 - 0.08],
                0.0055,
                0.0,
            );
            // Two stays per side from the band's edge to the axle.
            for side in [-1.0f32, 1.0] {
                for (back, end) in [(0.16f32, 0.0f32), (0.62, 0.006)] {
                    let a = a1 - back;
                    let at =
                        |rr: f32, x: f32| hub + Vec3::new(side * x, a.cos() * rr, a.sin() * rr);
                    let foot = hub + Vec3::new(side * 0.0635, end, 0.004 + end);
                    small::rod(
                        p.slot("metal"),
                        &[
                            at(r - 0.0060, 0.0290),
                            at(r - 0.0090, 0.0350),
                            at(r - 0.0300, 0.0480),
                            at(r * 0.5, 0.0610),
                            foot,
                        ],
                        0.0022,
                        5,
                        5,
                    );
                }
            }
            continue;
        }
        arc_strip(p.slot("chrome"), hub, r, a0, a1, 0.03, 0.0035, n);
        if hi {
            arc_strip(
                p.slot("paint_red"),
                hub,
                r + 0.003,
                a0 + 0.08,
                a1 - 0.08,
                0.0055,
                0.0012,
                n,
            );
            // One stay per side from the fender's back half to the axle.
            for side in [-1.0f32, 1.0] {
                let a = a1 - 0.3;
                let at = hub + Vec3::new(side * 0.03, a.cos() * r, a.sin() * r);
                p.slot("metal")
                    .tube(at, hub + Vec3::X * side * 0.05, 0.0025, 0.0025, 4, false);
            }
        }
    }
    // The rack (in the frame's paint, as in the photo): two side rails and
    // the cross bars on the deck, struts down to the dropouts and forward
    // to the seat stays' top.
    let back = folding_rack(d, f);
    let front_z = f.bb.z + f.seat_dir.z * d.stays_at + 0.03;
    let deck_y = back.y;
    let rail = |x: f32, z: f32| Vec3::new(x, deck_y, z);
    let sides = if close {
        8
    } else if hi {
        6
    } else {
        3
    };
    for x in [-0.07f32, 0.07] {
        p.slot("frame")
            .tube(rail(x, front_z), rail(x, back.z), 0.005, 0.005, sides, true);
        p.slot("frame").tube(
            rail(x, back.z),
            f.rear_hub + Vec3::X * x.signum() * 0.06,
            0.005,
            0.005,
            sides,
            true,
        );
        if hi {
            // Down to a lug at the seat tube's side.
            let side = Vec3::X * x.signum();
            let lug = f.bb + f.seat_dir * (d.stays_at + 0.034) + side * 0.0205;
            p.slot("frame").tube(
                rail(x, front_z),
                lug - side * 0.001,
                0.004,
                0.004,
                if level == Level::Close { 8 } else { 4 },
                true,
            );
            if level == Level::Close {
                p.slot("frame").cuboid(
                    lug,
                    Vec3::new(0.0040, 0.0085, 0.0070),
                    Quat::from_rotation_arc(Vec3::Y, f.seat_dir),
                );
                frame::bolt(p.slot("metal"), lug + side * 0.0040, side, 0.0036, 0.0022);
            }
        }
    }
    let bars = if hi { 4 } else { 2 };
    for i in 0..bars {
        let z = front_z + (back.z - front_z) * (i as f32 + 0.5) / bars as f32;
        p.slot("frame")
            .tube(rail(-0.07, z), rail(0.07, z), 0.004, 0.004, sides, true);
    }
    if !hi {
        return;
    }
    if level == Level::Group {
        // The chainguard: a plate over the ring and the top of the chain.
        let ring = d.rings.0;
        let guard_from = f.bb + Vec3::new(0.068, ring + 0.016, -0.03);
        let guard_to = f.rear_hub + Vec3::new(0.068, 0.05, -0.12);
        let along = (guard_to - guard_from).normalize();
        p.slot("chrome").cuboid(
            guard_from.lerp(guard_to, 0.5),
            Vec3::new(0.002, 0.02, guard_from.distance(guard_to) * 0.5),
            Quat::from_rotation_arc(Vec3::NEG_Z, -along),
        );
        arc_strip(
            p.slot("chrome"),
            f.bb + Vec3::X * 0.068,
            ring + 0.012,
            -FRAC_PI_2 - 0.6,
            -0.1,
            0.004,
            0.012,
            8,
        );
    }
    // The bottle dynamo on the right fork blade, its roller on the tyre's
    // wall.
    let blade = f.fork_blade();
    let at = blade[FORK_BLADE_POINTS / 2] + Vec3::X * 0.06;
    if close {
        small::dynamo(p, f, at);
        return;
    }
    p.slot("chrome").tube(
        at + f.steer_dir * 0.03,
        at - f.steer_dir * 0.045,
        0.015,
        0.013,
        8,
        true,
    );
    p.slot("component").tube(
        at + f.steer_dir * 0.045,
        at + f.steer_dir * 0.03,
        0.007,
        0.007,
        6,
        true,
    );
}

/// Where each [`HOTSPOT_SLOTS`] anchor sits on the bike (model space).
fn hotspots(d: &Design, f: &Frame) -> [(&'static str, Vec3); 17] {
    let cluster = f.bb + f.seat_dir * d.top_tube_at;
    let post_top = f.saddle - Vec3::Y * 0.035 + Vec3::Z * -0.025;
    let ring = d.rings.0;
    let chain_x = Vec3::X * 0.048;
    let derailleur = f.rear_hub + Vec3::new(0.065, -0.075, 0.02);
    let (hoods, _, _) = grips(d);
    let (a, b) = (f.bb, f.head_bottom);
    let down = (b - a).normalize();
    let up_from_down =
        Vec3::new(0.0, -down.z, down.y).normalize() * if down.z < 0.0 { 1.0 } else { -1.0 };
    let diag = Vec3::new(
        0.0,
        std::f32::consts::FRAC_1_SQRT_2,
        std::f32::consts::FRAC_1_SQRT_2,
    );
    let r = d.wheel_radius;
    HOTSPOT_SLOTS.map(|slot| {
        let at = match slot {
            "frame" => cluster.lerp(f.head_top, 0.5) + Vec3::Y * 0.02,
            "wheels" => f.front_hub + Vec3::new(0.0, diag.y, -diag.z) * (r - d.tyre - 0.01),
            "tyres" => f.rear_hub + diag * (r - d.tyre * 0.5),
            "groupset" => f.rear_hub + Vec3::new(0.07, -0.05, 0.015),
            "crankset" => f.bb + Vec3::new(0.055, ring * 0.7, -ring * 0.4),
            "cassette" => f.rear_hub + Vec3::X * 0.05,
            "chain" => (f.bb + chain_x - Vec3::Y * ring).lerp(derailleur, 0.5),
            "cockpit" => f.bar_clamp + Vec3::Y * 0.02,
            "bar_tape" => f.bar_clamp + hoods[1],
            "saddle" => f.saddle + Vec3::Y * 0.01,
            "seatpost" => (seat_tube_top(d, f) - f.seat_dir * 0.05).lerp(post_top, 0.6),
            "pedals" => f.bb + Vec3::new(PEDAL_X, d.crank, 0.0),
            "bottle_cages" => {
                a.lerp(b, 0.45) + up_from_down * (d.tube * 1.15 * d.aero.min(1.6) + 0.04)
            }
            "lights" => f.bar_clamp + Vec3::new(0.0, -0.04, -0.05),
            "computer" => f.bar_clamp + Vec3::new(0.0, 0.03, -0.08),
            "bag" => cluster.lerp(f.head_top, 0.82) + Vec3::Y * 0.06,
            "paint" => a.lerp(b, 0.5) + Vec3::X * 0.03,
            other => unreachable!("slot {other}"),
        };
        (slot, at)
    })
}

/// Slot of a part in the far LOD: few materials (few draw calls).
fn far_slot(name: &str) -> &'static str {
    match name {
        "skin" | "hair" => "skin",
        "shoe" | "sock" => "shoe",
        "helmet" | "helmet_detail" => "helmet",
        "jersey" => "jersey",
        "accent" => "jersey",
        "shorts" => "shorts",
        "frame" | "decal" => "frame",
        // The "newk it" livery: its flake frame and the pink tape.
        "flake" => "flake",
        "bar_tape_pink" | "livery_pink" => "livery_pink",
        // The folding bike's coloured tyres, grips and pedals.
        "tyre_colour" | "grip" => "tyre_colour",
        _ => "tyre",
    }
}

/// A fresh bike rig of `profile` with the default rider (tests, tools).
pub fn rig(profile: ProfileId) -> BikeRig {
    let r = rider::build(rider::Detail::High);
    let rig = RiderRig::from_model(&r).expect("rider rig");
    let d = design(profile);
    rig_of(&d, &Frame::new(&d, &rig))
}

#[cfg(test)]
mod golden;
#[cfg(test)]
mod small_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stable::Stable;

    /// The area (m²) two triangles that face the same way share in one
    /// plane (within 0.1 mm), else 0.
    fn shared_plane_area(a: &[Vec3; 3], b: &[Vec3; 3]) -> f32 {
        let normal = |t: &[Vec3; 3]| (t[1] - t[0]).cross(t[2] - t[0]).normalize_or_zero();
        let n = normal(a);
        if n == Vec3::ZERO
            || n.dot(normal(b)) < 0.9999
            || b.iter().any(|p| (*p - a[0]).dot(n).abs() > 1e-4)
        {
            return 0.0;
        }
        // `b` cut off at the three edges of `a`.
        let mut poly = b.to_vec();
        for k in 0..3 {
            let inside = n.cross(a[(k + 1) % 3] - a[k]).normalize_or_zero();
            let side = |p: Vec3| (p - a[k]).dot(inside);
            let mut cut = Vec::new();
            for i in 0..poly.len() {
                let (p, q) = (poly[i], poly[(i + 1) % poly.len()]);
                let (dp, dq) = (side(p), side(q));
                if dp >= 0.0 {
                    cut.push(p);
                }
                if (dp >= 0.0) != (dq >= 0.0) {
                    cut.push(p + (q - p) * (dp / (dp - dq)));
                }
            }
            poly = cut;
        }
        (1..poly.len().saturating_sub(1))
            .map(|i| (poly[i] - poly[0]).cross(poly[i + 1] - poly[0]).length() * 0.5)
            .sum()
    }

    /// The eight bikes of the files: every profile's, and the "newk it"
    /// bike on the aero frame.
    fn eight_bikes() -> Vec<(&'static str, Model)> {
        let (r, low) = riders();
        let mut out: Vec<(&'static str, Model)> = ProfileId::ALL
            .iter()
            .map(|p| {
                (
                    crate::kinds::id_of(crate::export::bike_file(*p)),
                    build(*p, &r, &low),
                )
            })
            .collect();
        out.push((
            crate::kinds::id_of(crate::livery::FILE),
            build_with(
                ProfileId::RoadAero,
                &r,
                &low,
                &[crate::livery::FRAME_VARIANT],
            ),
        ));
        out
    }

    /// The rig nodes that carry meshes.
    const MESH_NODES: [&str; 8] = [
        ROOT,
        WHEEL_FRONT,
        WHEEL_REAR,
        CRANK,
        PEDAL[0],
        PEDAL[1],
        HANDLEBAR,
        SADDLE,
    ];

    /// What [`golden`] holds of a bike, measured from its model: the rig
    /// nodes' places, the lengths, the paint slots per rig node.
    #[allow(clippy::type_complexity)]
    fn measured(
        m: &Model,
    ) -> (
        Vec<(String, Vec3)>,
        Vec<(String, f32)>,
        Vec<(String, Vec<String>)>,
    ) {
        let mut points = Vec::new();
        let mut names: Vec<String> = [WHEEL_FRONT, WHEEL_REAR, TYRE_CROWN, CRANK, SADDLE]
            .iter()
            .chain(&PEDAL)
            .chain(&HOODS)
            .chain(&TOPS)
            .chain(&DROPS)
            .chain(&HOOD_BODY)
            .chain(&HOTSPOTS)
            .map(|n| n.to_string())
            .collect();
        names.push(HANDLEBAR.into());
        names.push(FOLD_HINGE.into());
        for n in names {
            if let Some(p) = m.position(&n) {
                points.push((n, p));
            }
        }
        let mut scalars = Vec::new();
        // The tyres' outer radius about their hubs (the tread's tips).
        for node in [WHEEL_FRONT, WHEEL_REAR] {
            let i = m.node(node).unwrap();
            let r = m.nodes[i]
                .primitives
                .iter()
                .filter(|p| m.materials[p.material].name.starts_with("tyre"))
                .flat_map(|p| p.positions.iter())
                .map(|v| v[1].hypot_st(v[2]))
                .fold(0.0f32, f32::max);
            scalars.push((format!("{node}.tyre_radius"), r));
        }
        // The saddle's top (what the rider sits on).
        let i = m.node(SADDLE).unwrap();
        let w = m.world(i);
        let top = m.nodes[i]
            .primitives
            .iter()
            .flat_map(|p| p.positions.iter())
            .map(|v| w.transform_point3(Vec3::from(*v)).y)
            .fold(f32::MIN, f32::max);
        scalars.push(("saddle.top".into(), top));
        let rig = BikeRig::from_model(m).unwrap();
        scalars.push(("rig.wheel_radius".into(), rig.wheel_radius));
        scalars.push(("rig.tyre_crown".into(), rig.tyre_crown));
        scalars.push(("rig.wheelbase".into(), rig.wheelbase));
        scalars.push(("rig.crank_length".into(), rig.crank_length));
        scalars.push(("rig.pedal_x".into(), rig.pedal_x[1]));
        for n in HOOD_BODY {
            if let Some(i) = m.node(n) {
                let (q, s) = (m.nodes[i].rotation, m.nodes[i].scale);
                for (k, v) in [q.x, q.y, q.z, q.w, s.x, s.y, s.z].into_iter().enumerate() {
                    scalars.push((
                        format!("{n}.{}", ["qx", "qy", "qz", "qw", "sx", "sy", "sz"][k]),
                        v,
                    ));
                }
            }
        }
        let slots = MESH_NODES
            .iter()
            .map(|n| {
                let mut s = slot_names(m, n);
                s.sort();
                s.dedup();
                (n.to_string(), s)
            })
            .collect();
        (points, scalars, slots)
    }

    /// Regression (the review of the bikes): a fitted bike's close level
    /// was built in one go in the frame that first showed it (100 ms and
    /// more). In steps it is the same bike, and no step is a large part of
    /// it: a frame can take a few and go on.
    #[test]
    fn a_close_bike_built_in_steps_is_the_same_bike() {
        let rider = std::sync::Arc::new(crate::rider::build(crate::rider::Detail::High));
        for (profile, v) in [
            (ProfileId::Gravel, "wheel-gravel-carbon"),
            (ProfileId::RoadAero, crate::livery::FRAME_VARIANT),
            (ProfileId::Folding, "computer-large"),
        ] {
            let r = rider.clone();
            let mut steps =
                crate::steps::Steps::new(
                    async move { build_close_in_steps(profile, &r, &[v]).await },
                );
            let (mut n, mut worst, mut sum) = (0, 0.0f64, 0.0);
            let m = loop {
                let t = std::time::Instant::now();
                let done = steps.step();
                let t = t.elapsed().as_secs_f64() * 1e3;
                n += 1;
                sum += t;
                worst = worst.max(t);
                if t > 2.0 {
                    println!("  step {n}: {t:.1} ms");
                }
                if let Some(m) = done {
                    break m;
                }
            };
            println!("{profile:?} {v}: {sum:.1} ms in {n} steps, the longest {worst:.1} ms");
            assert!(n >= 9, "{n} steps");
            assert!(m == build_close(profile, &rider, &[v]), "{profile:?}");
        }
    }

    /// The realistic bikes keep the rig (the realism plan's bikes, every
    /// stage): hub centres, the tyres' outer radius, the tyre crown, the
    /// crank and pedal axles, the saddle and its top, every grip and hood
    /// node, the 17 hotspots and the fold hinge of all eight bikes are
    /// where the generator of 2026-12-26 had them, to 0.1 mm – riders sit,
    /// pedal, steer and hold the bars as before, whatever the shapes
    /// become. `OCW_BIKE_GOLDEN=print` prints the table instead.
    #[test]
    fn the_rig_is_where_it_was() {
        let bikes = eight_bikes();
        if std::env::var("OCW_BIKE_GOLDEN").is_ok_and(|v| v == "print") {
            println!("pub const BIKES: &[Golden] = &[");
            for (id, m) in &bikes {
                let (points, scalars, slots) = measured(m);
                println!("    Golden {{\n        bike: {id:?},\n        points: &[");
                for (n, p) in points {
                    println!("            ({n:?}, [{:.5}, {:.5}, {:.5}]),", p.x, p.y, p.z);
                }
                println!("        ],\n        scalars: &[");
                for (n, v) in scalars {
                    println!("            ({n:?}, {v:.5}),");
                }
                println!("        ],\n        slots: &[");
                for (n, s) in slots {
                    println!("            ({n:?}, &{s:?}),");
                }
                println!("        ],\n    }},");
            }
            println!("];");
            return;
        }
        assert_eq!(golden::BIKES.len(), 8, "the golden table is empty");
        for (id, m) in &bikes {
            let g = golden::BIKES
                .iter()
                .find(|g| g.bike == *id)
                .unwrap_or_else(|| panic!("{id}: no golden numbers"));
            let (points, scalars, _) = measured(m);
            assert_eq!(
                points.len(),
                g.points.len(),
                "{id}: a rig node came or went"
            );
            for (name, want) in g.points {
                let got = points
                    .iter()
                    .find(|(n, _)| n == name)
                    .unwrap_or_else(|| panic!("{id}: no node {name}"))
                    .1;
                let off = got.distance(Vec3::from(*want));
                assert!(
                    off < 1e-4,
                    "{id}: {name} moved by {:.2} mm ({got} from {want:?})",
                    off * 1e3
                );
            }
            assert_eq!(scalars.len(), g.scalars.len(), "{id}");
            for (name, want) in g.scalars {
                let got = scalars
                    .iter()
                    .find(|(n, _)| n == name)
                    .unwrap_or_else(|| panic!("{id}: no {name}"))
                    .1;
                assert!(
                    (got - want).abs() < 1e-4,
                    "{id}: {name} is {got:.5}, was {want:.5}"
                );
            }
        }
    }

    /// The realistic bikes keep every paint zone (every stage): each paint
    /// slot a rig node carried on 2026-12-26 is still on that node, at the
    /// group level and at the close level – what the workshop paints and
    /// swaps (frame, rims, tyres and their walls, tape, saddle, bottles,
    /// the "newk it" colours) stays paintable. New slots may come.
    #[test]
    fn every_slot_is_still_there() {
        assert_eq!(golden::BIKES.len(), 8, "the golden table is empty");
        let (r, _) = riders();
        for (id, m) in &eight_bikes() {
            let g = golden::BIKES.iter().find(|g| g.bike == *id).unwrap();
            let variants: &[&str] = if *id == crate::kinds::id_of(crate::livery::FILE) {
                &[crate::livery::FRAME_VARIANT]
            } else {
                &[]
            };
            let profile = ProfileId::ALL
                .into_iter()
                .find(|p| crate::kinds::id_of(crate::export::bike_file(*p)) == *id)
                .unwrap_or(ProfileId::RoadAero);
            let close = build_close(profile, &r, variants);
            for (node, slots) in g.slots {
                let group = slot_names(m, node);
                // The close level of a node: its `close_` child, or the
                // group meshes where it has none.
                let near = match close.node(&crate::model::close_name(node)) {
                    Some(_) => slot_names(&close, &crate::model::close_name(node)),
                    None => group.clone(),
                };
                // The wheels draw no more pieces than they did (BK1: the
                // group level costs no more draws).
                if matches!(*node, WHEEL_FRONT | WHEEL_REAR) {
                    assert!(
                        group.len() <= slots.len(),
                        "{id}: {node} has new slots at the group level: {group:?}"
                    );
                }
                for s in *slots {
                    assert!(
                        group.iter().any(|n| n == s),
                        "{id}: {node} lost the slot {s} (group level)"
                    );
                    assert!(
                        near.iter().any(|n| n == s),
                        "{id}: {node} lost the slot {s} (close level)"
                    );
                }
            }
            for h in HOTSPOTS {
                assert!(m.node(h).is_some(), "{id}: {h}");
            }
        }
    }

    /// The group and the far level cost no more than the bikes did on
    /// 2026-12-26 (triangles of the near model and of `lod1`, draws of
    /// both): the close level is what the realistic shapes add, and only
    /// the nearest bikes show it.
    #[test]
    fn group_and_far_levels_are_no_heavier_than_they_were() {
        // (file, near triangles, lod1 triangles, near draws, lod1 draws)
        let was = [
            ("bikes/bike-road-endurance", 5_528, 1_514, 22, 7),
            ("bikes/bike-road-aero", 5_440, 1_514, 22, 7),
            ("bikes/bike-road-climbing", 5_512, 1_514, 22, 7),
            ("bikes/bike-tt", 4_756, 1_578, 21, 7),
            ("bikes/bike-gravel", 9_256, 1_514, 24, 7),
            ("bikes/bike-mtb-hardtail", 7_684, 1_430, 22, 7),
            ("bikes/bike-folding", 8_912, 1_766, 23, 8),
            ("bikes/bike-road-aero-newkit", 12_493, 1_514, 41, 8),
        ];
        let bikes = eight_bikes();
        assert_eq!(bikes.len(), was.len());
        for (id, m) in &bikes {
            let (_, near, far, draws, far_draws) = *was
                .iter()
                .find(|w| w.0 == *id)
                .unwrap_or_else(|| panic!("{id}"));
            let lod1 = m.node(LOD1).unwrap();
            let far_now = m.triangles_below(Some(lod1));
            let near_now = m.triangles() - far_now;
            let far_draws_now: usize = (0..m.nodes.len())
                .filter(|i| m.is_below(*i, lod1))
                .map(|i| m.nodes[i].primitives.len())
                .sum();
            let draws_now =
                m.nodes.iter().map(|n| n.primitives.len()).sum::<usize>() - far_draws_now;
            assert!(
                !m.has_close_level(),
                "{id}: `build_with` has no close level"
            );
            assert!(near_now <= near, "{id}: group level {near_now} > {near}");
            assert!(far_now <= far, "{id}: far level {far_now} > {far}");
            assert!(draws_now <= draws, "{id}: {draws_now} draws > {draws}");
            assert!(
                far_draws_now <= far_draws,
                "{id}: {far_draws_now} far draws"
            );
        }
    }

    /// The far level's wheels are round at 40 m (BK5): their outline is
    /// within 5 mm of the tyre's circle (a pixel there is 14 mm at 1440
    /// lines), about as wide as the tyre, and none of the level's vertices
    /// carries a finish (it is drawn with plain materials).
    #[test]
    fn the_far_wheels_are_round() {
        for (id, m) in &eight_bikes() {
            let lod1 = m.node(LOD1).unwrap();
            for node in [WHEEL_FRONT, WHEEL_REAR] {
                let i = m.node(node).unwrap();
                let hub = Vec3::from(m.world(i).translation);
                let near = m.nodes[i].primitives.iter();
                let tyre: Vec<Vec3> = near
                    .filter(|p| m.materials[p.material].name.starts_with("tyre"))
                    .flat_map(|p| p.positions.iter().map(|v| Vec3::from(*v)))
                    .collect();
                let radius = tyre
                    .iter()
                    .map(|v| v.with_x(0.0).length())
                    .fold(0.0, f32::max);
                let half = tyre.iter().map(|v| v.x.abs()).fold(0.0, f32::max);
                let (mut reach, mut wide) = (vec![0.0f32; 90], 0.0f32);
                for p in &m.nodes[lod1].primitives {
                    assert!(p.uvs.iter().all(|uv| uv[0] == 0.0), "{id}");
                    if !m.materials[p.material].name.starts_with("tyre") {
                        continue;
                    }
                    for t in p.indices.chunks(3) {
                        for k in 0..3 {
                            let q = |k: usize| Vec3::from(p.positions[t[k % 3] as usize]) - hub;
                            // Along the edge, by 4 degrees round the hub.
                            for step in 0..=20 {
                                let v = q(k).lerp(q(k + 1), step as f32 / 20.0);
                                let r = v.with_x(0.0).length();
                                if r > radius + 1e-3 {
                                    continue; // the other wheel
                                }
                                let a = v.z.atan2_st(v.y).rem_euclid(TAU) / TAU * 90.0;
                                let slot = &mut reach[(a as usize).min(89)];
                                *slot = slot.max(r);
                                wide = wide.max(v.x.abs().min(half + 0.1));
                            }
                        }
                    }
                }
                let least = reach.iter().copied().fold(f32::MAX, f32::min);
                assert!(
                    least > radius - 0.005,
                    "{id} {node}: {least} of {radius} somewhere"
                );
                assert!(wide > half * 0.6, "{id} {node}: {wide} of {half}");
            }
        }
    }

    /// The file's close level (BK1): under the rig nodes, within its
    /// budget, and the file read back splits into the levels the
    /// generator built.
    #[test]
    fn the_file_holds_the_close_level_under_the_rig_nodes() {
        let (r, low) = riders();
        for p in ProfileId::ALL {
            let group = build(p, &r, &low);
            let file = build_file(p, &r, &low, &[]);
            assert!(file.has_close_level(), "{p:?}");
            for name in [WHEEL_FRONT, WHEEL_REAR] {
                let close = file
                    .node(&crate::model::close_name(name))
                    .unwrap_or_else(|| panic!("{p:?}: no close {name}"));
                assert_eq!(file.nodes[close].parent, file.node(name), "{p:?}");
                assert!(!file.nodes[close].primitives.is_empty());
            }
            let budget = crate::kinds::close_budget_of(
                crate::kinds::Kind::Bike,
                crate::export::bike_file(p),
            )
            .unwrap();
            let close = file.close_triangles();
            assert!(close <= budget, "{p:?}: close level {close}");
            assert!(close > group.triangles_below(group.node(WHEEL_FRONT)) * 4);
            assert_eq!(
                file.triangles() - file.close_only_triangles(),
                group.triangles(),
                "{p:?}: the group and far levels are `build_with`'s"
            );
            // Through a file and back: the levels come apart again.
            let read = crate::glb::read(&crate::glb::write(&file)).unwrap();
            let (back, close_part) = read.split_close();
            let close_part = close_part.unwrap();
            assert_eq!(back.nodes.len(), group.nodes.len(), "{p:?}");
            for (a, b) in back.nodes.iter().zip(&group.nodes) {
                assert_eq!((&a.name, a.parent), (&b.name, b.parent), "{p:?}");
            }
            assert_eq!(back.triangles(), group.triangles(), "{p:?}");
            assert_eq!(
                close_part.triangles(),
                build_close(p, &r, &[]).triangles(),
                "{p:?}"
            );
            assert!(BikeRig::from_model(&back).is_ok(), "{p:?}");
        }
    }

    /// Regression (2026-12-23, seen in a close-up): the crank axle's round
    /// end lay in the plane of the crank arm's face and was cut into teeth
    /// that flicker while the cranks turn. No two faces of different
    /// material of a bike's cranks, axle and pedals share a plane – every
    /// bike as shipped and with every crankset and pedal.
    #[test]
    fn no_two_crank_faces_share_a_plane() {
        // The check itself: a square's half over another's.
        let t = |x: f32, z: f32| {
            [
                Vec3::new(x, 0.0, z),
                Vec3::new(x, 1.0, z),
                Vec3::new(x + 1.0, 0.0, z),
            ]
        };
        assert!((shared_plane_area(&t(0.0, 0.0), &t(0.0, 0.0)) - 0.5).abs() < 1e-5);
        assert!((shared_plane_area(&t(0.0, 0.0), &t(0.5, 0.0)) - 0.125).abs() < 1e-5);
        assert_eq!(shared_plane_area(&t(0.0, 0.0), &t(0.0, 0.0005)), 0.0);
        assert_eq!(shared_plane_area(&t(0.0, 0.0), &t(2.0, 0.0)), 0.0);

        // The cranks of a level with the pedals on them.
        let faces = |m: &Model, cranks: &str| -> Vec<(usize, [Vec3; 3])> {
            [cranks, PEDAL[0], PEDAL[1]]
                .iter()
                .flat_map(|name| {
                    let i = m.node(name).unwrap_or_else(|| panic!("no {name}"));
                    let world = m.world(i);
                    m.nodes[i].primitives.iter().flat_map(move |p| {
                        p.indices.chunks(3).map(move |t| {
                            let at = |k: usize| {
                                world.transform_point3(Vec3::from(p.positions[t[k] as usize]))
                            };
                            (p.material, [at(0), at(1), at(2)])
                        })
                    })
                })
                .collect()
        };
        let mut bad = std::collections::BTreeSet::new();
        let mut check = |what: String, m: &Model, cranks: &str| {
            let f = faces(m, cranks);
            assert!(f.len() > 100, "{what}");
            for (i, (ma, a)) in f.iter().enumerate() {
                for (mb, b) in &f[i + 1..] {
                    // More than a hundredth of a square millimetre.
                    if ma != mb && shared_plane_area(a, b) > 1e-8 {
                        bad.insert(format!(
                            "{what}: {} and {} near {}",
                            m.materials[*ma].name, m.materials[*mb].name, a[0]
                        ));
                    }
                }
            }
        };
        for p in ProfileId::ALL {
            check(
                format!("{p:?} shipped"),
                crate::shipped::bike_model(p),
                CRANK,
            );
            let fitted = VARIANTS
                .iter()
                .filter(|v| {
                    v.fits.contains(&p.bike())
                        && matches!(v.slot, "crankset" | "groupset" | "pedals" | "frame")
                })
                .map(|v| v.id);
            for id in std::iter::once("stock").chain(fitted) {
                let m = build_file(
                    p,
                    crate::shipped::rider_model(),
                    crate::shipped::rider_low_model(),
                    &[id],
                );
                check(format!("{p:?} {id}"), &m, CRANK);
                let close = crate::model::close_name(CRANK);
                check(format!("{p:?} {id} close"), &m, &close);
            }
        }
        assert!(
            bad.is_empty(),
            "{}",
            bad.into_iter().collect::<Vec<_>>().join("\n")
        );
    }

    #[test]
    fn frames_are_built_from_their_geometry() {
        let rig = RiderRig::from_model(&rider::build(rider::Detail::High)).unwrap();
        for p in ProfileId::ALL {
            let d = design(p);
            let f = Frame::new(&d, &rig);
            // Both wheels on the ground, centred on the origin.
            assert!((f.front_hub.y - d.wheel_radius).abs() < 1e-5, "{p:?}");
            assert!((f.rear_hub.y - d.wheel_radius).abs() < 1e-5);
            assert!((f.front_hub.z + f.rear_hub.z).abs() < 1e-5);
            let wb = f.rear_hub.z - f.front_hub.z;
            let expect = if p == ProfileId::Mountain {
                1.15..1.3
            } else {
                0.95..1.1
            };
            assert!(expect.contains(&wb), "{p:?} wheelbase {wb}");
            // Bottom bracket below the hubs by the drop.
            assert!((f.bb.y - (d.wheel_radius - d.bb_drop)).abs() < 1e-5);
            // Saddle 0.65–0.8 m above the bottom bracket.
            let h = f.saddle.distance(f.bb);
            assert!((0.62..0.82).contains(&h), "{p:?} saddle height {h}");
        }
    }

    /// Regression (the user, 2026-11-18: "turn around the bike fork … it
    /// should point forward"): the front axle is ahead of the steering
    /// axis by the design's offset, the trail is a bike's, the crown sits
    /// on the axis and the blades bend forward, not backwards.
    #[test]
    fn forks_are_raked_forward() {
        let rig = RiderRig::from_model(&rider::build(rider::Detail::High)).unwrap();
        for p in ProfileId::ALL {
            let d = design(p);
            let f = Frame::new(&d, &rig);
            // The steering axis runs down and forward (−Z), its bottom
            // ahead of the top: the head tube leans back.
            assert!(f.steer_dir.y < 0.0 && f.steer_dir.z < 0.0, "{p:?}");
            assert!(f.head_bottom.z < f.head_top.z, "{p:?}");
            let rake = f.rake_dir();
            assert!(rake.z < 0.0 && rake.y > 0.0, "{p:?}: forward and up");
            assert!(rake.dot(f.steer_dir).abs() < 1e-6);
            // The axle ahead of the axis by the offset (the sign is the bug).
            let off = f.fork_offset();
            assert!(
                (off - d.rake).abs() < 1e-5,
                "{p:?}: offset {off} ≠ {}",
                d.rake
            );
            assert!(
                f.front_hub.z < f.steer_foot().z,
                "{p:?}: axle ahead of the axis"
            );
            // Trail: road 55–65 mm, gravel a little more, MTB 90–125 mm.
            let trail = f.trail();
            let range = match p {
                ProfileId::Mountain => 0.09..0.125,
                ProfileId::Gravel => 0.055..0.075,
                _ => 0.05..0.066,
            };
            assert!(range.contains(&trail), "{p:?}: trail {trail}");
            // The crown on the axis, the blade ends at the axle.
            let blade = f.fork_blade();
            assert!(blade[0].distance(f.head_bottom) < 1e-6, "{p:?}");
            assert!(
                blade[FORK_BLADE_POINTS - 1].distance(f.front_hub) < 1e-5,
                "{p:?}"
            );
            // The blade's offset from the axis only grows downwards and
            // stays behind the straight crown–axle line (bent forward).
            let mut last = -1e-6;
            for (i, b) in blade.iter().enumerate() {
                let o = (*b - f.head_bottom).dot(rake);
                assert!(
                    o >= last - 1e-6,
                    "{p:?}: point {i} bends back ({o} < {last})"
                );
                let s = i as f32 / (FORK_BLADE_POINTS - 1) as f32;
                assert!(o <= off * s + 1e-6, "{p:?}: point {i} ahead of the chord");
                last = o;
            }
        }
    }

    /// Regression (the user, 2026-11-26: "remove the white squares on the
    /// frame and rims … do it on all models"): no frame or wheel of any
    /// profile, with any wheel, tyre or bag fitted, carries a near-white
    /// panel – the down tube shows the paint, the rims (shallow, deep,
    /// three-spoke, disc) their rim colour. The only white parts left are
    /// the bottles, the time-trial tyres' wall stripe (on the tyre, outside
    /// the rim) and the catalogue bag's reflective strip; the shipped files
    /// have no decal material at all.
    #[test]
    fn frames_and_rims_have_no_white_panels() {
        let near = rider::build(rider::Detail::High);
        let low = rider::build(rider::Detail::Low);
        let white = |m: &Model, i: usize| m.materials[i].color[..3].iter().all(|c| *c > 0.75);
        for p in ProfileId::ALL {
            let mut fits: Vec<&str> = VARIANTS
                .iter()
                .filter(|v| matches!(v.slot, "wheels" | "tyres" | "bag"))
                .filter(|v| v.fits.contains(&p.bike()))
                .map(|v| v.id)
                .collect();
            fits.push("stock");
            for v in fits {
                let m = build_with(p, &near, &low, &[v]);
                let (d, _) = configure(p, &[v]);
                let rim_out = d.wheel_radius - d.tyre + 0.004;
                for name in [ROOT, WHEEL_FRONT, WHEEL_REAR] {
                    let n = m.node(name).unwrap();
                    for pr in &m.nodes[n].primitives {
                        let slot = m.materials[pr.material].name.as_str();
                        if !white(&m, pr.material) || slot == "bottle" {
                            continue;
                        }
                        assert_eq!(slot, "decal", "{p:?} {v}: white {slot} on {name}");
                        if name == ROOT {
                            assert_eq!(v, "bag-top-tube", "{p:?}: white panel on the frame");
                        } else {
                            assert_eq!(v, "tyre-road-25-tt", "{p:?}: white panel on a wheel");
                            for q in &pr.positions {
                                // Radius about the hub (the axle is X).
                                let r = q[1].hypot_st(q[2]);
                                assert!(r > rim_out, "{p:?} {v}: stripe on the rim ({r})");
                            }
                        }
                    }
                }
                // The far LOD's bike has no white panel either.
                let lod = m.node(LOD1).unwrap();
                assert!(
                    m.nodes[lod]
                        .primitives
                        .iter()
                        .all(|pr| m.materials[pr.material].name != "decal"),
                    "{p:?} {v}: decal in the far LOD"
                );
            }
            let file = format!(
                "{}/../../artwork/3dmodels/{}",
                env!("CARGO_MANIFEST_DIR"),
                crate::export::bike_file(p)
            );
            let bytes = std::fs::read(&file).unwrap();
            assert_eq!(&bytes[..4], b"glTF", "{file}: run git lfs pull");
            let shipped = crate::glb::read(&bytes).unwrap();
            assert!(
                shipped.nodes.iter().all(|n| n
                    .primitives
                    .iter()
                    .all(|pr| shipped.materials[pr.material].name != "decal")),
                "{file}: white decal panels (run model export-all)"
            );
        }
    }

    /// The exported files agree: in every shipped bike the front wheel is
    /// ahead of the head tube's axis by the offset, and the fork's mesh
    /// reaches the axle ahead of the axis (read back into the app's −Z
    /// forward; the file itself faces +Z).
    #[test]
    fn exported_bikes_have_forward_raked_forks() {
        let r = rider::build(rider::Detail::High);
        let rig = RiderRig::from_model(&r).unwrap();
        for p in ProfileId::ALL {
            let d = design(p);
            let f = Frame::new(&d, &rig);
            let file = format!(
                "{}/../../artwork/3dmodels/{}",
                env!("CARGO_MANIFEST_DIR"),
                crate::export::bike_file(p)
            );
            let bytes = std::fs::read(&file).unwrap();
            assert_eq!(&bytes[..4], b"glTF", "{file}: run git lfs pull");
            let m = crate::glb::read(&bytes).unwrap();
            let hub = m.position(WHEEL_FRONT).unwrap();
            assert!(
                hub.distance(f.front_hub) < 1e-4,
                "{p:?}: {hub} vs {}",
                f.front_hub
            );
            // The frame's geometry in the file: the axis from its head
            // tube, the offset measured from it.
            let ha = d.head_angle.to_radians();
            let steer = Vec3::new(0.0, -ha.sin(), -ha.cos());
            let foot = f.head_bottom + steer * (hub - f.head_bottom).dot(steer);
            let off = (hub - foot).dot(Vec3::new(0.0, ha.cos(), -ha.sin()));
            assert!(
                (off - d.rake).abs() < 1e-4,
                "{p:?}: offset in the file {off}"
            );
            // The fork's vertices near the axle height lie ahead of the
            // axis there (a fork mirrored or raked back would not).
            let bike = m.node(ROOT).unwrap();
            // The near model's triangle edges.
            let edges: Vec<(Vec3, Vec3)> = m.nodes[bike]
                .primitives
                .iter()
                .flat_map(|pr| {
                    pr.indices.chunks(3).flat_map(move |t| {
                        let v = |i: u32| Vec3::from(pr.positions[i as usize]);
                        [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])].map(|(a, b)| (v(a), v(b)))
                    })
                })
                .collect();
            // Mean offset ahead of the axis where the mesh cuts the level
            // y beside the wheel near the axis (the blades / legs): the
            // edges crossing it, a ring's centre on average.
            let offset_at = |y: f32| {
                let axis = f.head_bottom + steer * ((y - f.head_bottom.y) / steer.y);
                let near: Vec<f32> = edges
                    .iter()
                    .filter(|(a, b)| (a.y - y) * (b.y - y) < 0.0)
                    .map(|(a, b)| a.lerp(*b, (y - a.y) / (b.y - a.y)))
                    .filter(|v| (v.z - axis.z).abs() < 0.07)
                    .filter(|v| v.x.abs() > 0.025 && v.x.abs() < 0.085)
                    .map(|v| (axis.z - v.z) * ha.sin())
                    .collect();
                assert!(!near.is_empty(), "{p:?}: no fork at height {y}");
                near.iter().sum::<f32>() / near.len() as f32
            };
            let at_axle = offset_at(hub.y + 0.02);
            assert!(
                at_axle > 0.6 * d.rake,
                "{p:?}: dropouts {at_axle} not ahead"
            );
            // Halfway down a rigid fork is still close to the axis (it
            // bends forward at the bottom); the regression had 0.85 × the
            // offset there (bent backwards at the dropouts).
            if !d.suspension {
                let mid = offset_at(0.5 * (f.head_bottom.y + hub.y));
                assert!(mid < 0.5 * d.rake, "{p:?}: halfway {mid} of {}", d.rake);
            }
        }
    }

    #[test]
    fn bike_models_have_their_nodes_and_rig() {
        let r = rider::build(rider::Detail::High);
        let low = rider::build(rider::Detail::Low);
        for p in ProfileId::ALL {
            let m = build(p, &r, &low);
            for n in REQUIRED {
                assert!(m.node(n).is_some(), "{p:?}: {n}");
            }
            let rig = BikeRig::from_model(&m).unwrap();
            let fresh = super::rig(p);
            assert!(
                rig.saddle.distance(fresh.saddle) < 1e-5,
                "{p:?}: anchors read back"
            );
            assert!(rig.hoods[1].distance(fresh.hoods[1]) < 1e-5);
            assert!((rig.crank_length - fresh.crank_length).abs() < 1e-5);
            assert!((rig.wheel_radius - fresh.wheel_radius).abs() < 1e-5);
            assert!((rig.tyre_crown - fresh.tyre_crown).abs() < 1e-5);
            assert!((rig.wheelbase - fresh.wheelbase).abs() < 1e-5);
            assert!(rig.tyre_crown > 0.01, "{p:?}");
            let lod1 = m.node(LOD1).unwrap();
            let far = m.triangles_below(Some(lod1));
            let near = m.triangles() - far;
            // The far model is well under half the group level (whose
            // wheels are lighter than the plain ones were).
            assert!(far * 5 < near * 2, "{p:?}: far {far} near {near}");
            assert!(near < 12_000, "{p:?}: {near}");
            // The far LOD is a handful of draw calls.
            assert!(m.nodes[lod1].primitives.len() <= 8, "{p:?}");
            assert_eq!(rig.aero_bars, p == ProfileId::TimeTrial);
        }
    }

    fn riders() -> (Model, Model) {
        (
            rider::build(rider::Detail::High),
            rider::build(rider::Detail::Low),
        )
    }

    /// Spec §14 Phase 4, 4B: one hotspot anchor per slot on every bike, on
    /// the bike (inside its outline) and not two at the same spot.
    #[test]
    fn every_bike_has_a_hotspot_anchor_per_slot() {
        assert_eq!(
            HOTSPOT_SLOTS.map(hotspot_node),
            crate::pose::bike_nodes::HOTSPOTS.map(String::from)
        );
        let (r, low) = riders();
        for p in ProfileId::ALL {
            let m = build(p, &r, &low);
            let rig = BikeRig::from_model(&m).unwrap();
            let half = rig.wheelbase * 0.5 + rig.wheel_radius + 0.05;
            let mut seen: Vec<Vec3> = Vec::new();
            for slot in HOTSPOT_SLOTS {
                let i = m
                    .node(&hotspot_node(slot))
                    .unwrap_or_else(|| panic!("{p:?} {slot}"));
                let at = m.position(&hotspot_node(slot)).unwrap();
                assert!(m.nodes[i].primitives.is_empty(), "an empty anchor");
                assert_eq!(m.nodes[i].parent, m.node(ROOT));
                assert!(at.z.abs() < half, "{p:?} {slot}: {at}");
                assert!((0.0..1.3).contains(&at.y), "{p:?} {slot}: {at}");
                assert!(at.x.abs() < 0.42, "{p:?} {slot}: {at}");
                assert!(
                    seen.iter().all(|s| s.distance(at) > 0.01),
                    "{p:?} {slot}: on another anchor"
                );
                seen.push(at);
            }
            // The saddle's anchor is at the saddle, the pedals' at the
            // right pedal.
            assert!(m.position("hs_saddle").unwrap().distance(rig.saddle) < 0.02);
            let pedal = m.position(PEDAL[1]).unwrap();
            assert!(m.position("hs_pedals").unwrap().distance(pedal) < 1e-4);
        }
    }

    #[test]
    fn variants_are_unique_and_name_a_slot() {
        for (i, v) in VARIANTS.iter().enumerate() {
            assert!(VARIANTS[i + 1..].iter().all(|w| w.id != v.id), "{}", v.id);
            assert!(HOTSPOT_SLOTS.contains(&v.slot), "{}", v.id);
            assert!(!v.fits.is_empty(), "{}", v.id);
            assert_eq!(variant(v.id), Some(v));
        }
        assert_eq!(variant("stock"), None);
        assert_eq!(variant("wheel-carbon-45").unwrap().slot, "wheels");
    }

    /// Every bike with every variant that fits it: a valid model (nodes,
    /// anchors, rig, budgets), the profile's rig, and a visible change.
    #[test]
    fn every_bike_builds_with_every_fitting_variant() {
        let (r, low) = riders();
        for p in ProfileId::ALL {
            let stock = build(p, &r, &low);
            let stock_bytes = crate::glb::write(&stock);
            let stock_rig = BikeRig::from_model(&stock).unwrap();
            for v in VARIANTS.iter().filter(|v| v.fits.contains(&p.bike())) {
                let m = build_with(p, &r, &low, &[v.id]);
                for n in REQUIRED.iter().chain(&crate::pose::bike_nodes::HOTSPOTS) {
                    assert!(m.node(n).is_some(), "{p:?} {}: {n}", v.id);
                }
                let rig = BikeRig::from_model(&m).unwrap();
                assert!(rig.saddle.distance(stock_rig.saddle) < 1e-6, "{}", v.id);
                assert!(rig.hoods[1].distance(stock_rig.hoods[1]) < 1e-6);
                assert_eq!(rig.wheel_radius, stock_rig.wheel_radius);
                assert_eq!(rig.wheelbase, stock_rig.wheelbase);
                let lod1 = m.node(LOD1).unwrap();
                let far = m.triangles_below(Some(lod1));
                let near = m.triangles() - far;
                assert!(near < 14_000, "{p:?} {}: {near}", v.id);
                assert!(m.triangles() <= crate::manifest::MAX_TRIANGLES_BIKE);
                assert!((1..=crate::manifest::MAX_TRIANGLES_LOD1).contains(&far));
                assert!(m.nodes[lod1].primitives.len() <= 8, "{p:?} {}", v.id);
                for mat in &m.materials {
                    assert!(crate::slots::get(&mat.name).is_some(), "{}", mat.name);
                }
                assert_ne!(
                    crate::glb::write(&m),
                    stock_bytes,
                    "{p:?} {}: looks like stock",
                    v.id
                );
            }
        }
    }

    fn slot_names(m: &Model, node: &str) -> Vec<String> {
        let n = m.node(node).unwrap();
        m.nodes[n]
            .primitives
            .iter()
            .map(|p| m.materials[p.material].name.clone())
            .collect()
    }

    /// The "newk it" bike (spec 14 Phase 15, *The "newk it" bike*): the
    /// aero frame's rig (it rides and poses like every road-aero bike),
    /// the livery's slots on frame, rims, bars and bottles, no plain
    /// `frame` paint, within the bike budgets with a far model of at most
    /// eight meshes.
    #[test]
    fn the_newkit_bike_has_its_livery_and_the_aero_rig() {
        use crate::livery::*;
        let (r, low) = riders();
        let aero = BikeRig::from_model(&build(ProfileId::RoadAero, &r, &low)).unwrap();
        let m = build_with(ProfileId::RoadAero, &r, &low, &[FRAME_VARIANT]);
        let rig = BikeRig::from_model(&m).unwrap();
        assert!(rig.saddle.distance(aero.saddle) < 1e-6);
        for (a, b) in [
            (rig.hoods, aero.hoods),
            (rig.tops, aero.tops),
            (rig.drops, aero.drops),
        ] {
            assert!(a[0].distance(b[0]) < 1e-6 && a[1].distance(b[1]) < 1e-6);
        }
        assert!(rig.crank.distance(aero.crank) < 1e-6);
        assert_eq!(
            (rig.wheel_radius, rig.wheelbase, rig.crank_length),
            (aero.wheel_radius, aero.wheelbase, aero.crank_length)
        );
        let frame = slot_names(&m, ROOT);
        for s in [
            FLAKE,
            PINK,
            LIGHT,
            YELLOW,
            BLUE,
            GREEN,
            WHITE,
            INK,
            BOTTLE_BLACK,
        ] {
            assert!(frame.iter().any(|n| n == s), "frame: {s} in {frame:?}");
        }
        assert!(!frame.iter().any(|n| n == "frame"), "{frame:?}");
        assert!(slot_names(&m, HANDLEBAR).iter().any(|n| n == TAPE_PINK));
        let front = slot_names(&m, WHEEL_FRONT);
        let rear = slot_names(&m, WHEEL_REAR);
        assert!(front.iter().any(|n| n == PINK) && front.iter().any(|n| n == INK));
        assert!(rear.iter().any(|n| n == YELLOW));
        assert!(front.iter().any(|n| n == ANODISED) && rear.iter().any(|n| n == ANODISED));
        let lod1 = m.node(LOD1).unwrap();
        let far = m.triangles_below(Some(lod1));
        assert!(m.triangles() - far < 14_000, "{}", m.triangles() - far);
        assert!(m.triangles() <= crate::manifest::MAX_TRIANGLES_BIKE);
        assert!(m.nodes[lod1].primitives.len() <= 8);
        for mat in &m.materials {
            assert!(crate::slots::get(&mat.name).is_some(), "{}", mat.name);
        }
    }

    /// The livery is a paint for every road frame (the decals fitted to
    /// each frame's tubes); the "newk it" frame painted another colour
    /// keeps its build without the livery; parts in their slots replace
    /// its stock build (black tape, other wheels without the letters).
    #[test]
    fn the_newkit_livery_paints_road_frames_and_comes_off_with_parts() {
        use crate::livery::*;
        let (r, low) = riders();
        for p in [
            ProfileId::Road,
            ProfileId::RoadAero,
            ProfileId::RoadClimbing,
        ] {
            let stock = BikeRig::from_model(&build(p, &r, &low)).unwrap();
            let m = build_with(p, &r, &low, &[PAINT_VARIANT]);
            let names = slot_names(&m, ROOT);
            for s in [FLAKE, PINK, LIGHT, WHITE, INK] {
                assert!(names.iter().any(|n| n == s), "{p:?}: {s}");
            }
            assert!(
                BikeRig::from_model(&m)
                    .unwrap()
                    .saddle
                    .distance(stock.saddle)
                    < 1e-6
            );
            // Not the frame's stock build: only the paint.
            assert!(!slot_names(&m, HANDLEBAR).iter().any(|n| n == TAPE_PINK));
        }
        // Not on the other bike types.
        let tt = crate::glb::write(&build(ProfileId::TimeTrial, &r, &low));
        assert_eq!(
            crate::glb::write(&build_with(
                ProfileId::TimeTrial,
                &r,
                &low,
                &[PAINT_VARIANT]
            )),
            tt
        );
        let plain = build_with(ProfileId::RoadAero, &r, &low, &[FRAME_VARIANT, PAINT_PLAIN]);
        let names = slot_names(&plain, ROOT);
        assert!(names.iter().any(|n| n == "frame"));
        for s in [FLAKE, LIGHT, WHITE] {
            assert!(!names.iter().any(|n| n == s), "plain: {s}");
        }
        assert!(slot_names(&plain, HANDLEBAR).iter().any(|n| n == TAPE_PINK));
        let black = build_with(
            ProfileId::RoadAero,
            &r,
            &low,
            &["bar-tape-tacky", FRAME_VARIANT],
        );
        let bar = slot_names(&black, HANDLEBAR);
        assert!(bar.iter().any(|n| n == "bar_tape") && !bar.iter().any(|n| n == TAPE_PINK));
        let wheels = build_with(
            ProfileId::RoadAero,
            &r,
            &low,
            &[FRAME_VARIANT, "wheel-carbon-45"],
        );
        assert!(!slot_names(&wheels, WHEEL_REAR).iter().any(|n| n == YELLOW));
        assert!(!slot_names(&wheels, WHEEL_FRONT).iter().any(|n| n == PINK));
    }

    /// "newk it" on the shipped bike's down tube: the same word on both
    /// sides, every triangle facing out and above the paint, its letters in
    /// the drawn order and upright for a reader on that side (not mirrored,
    /// not upside down).
    #[test]
    fn the_newkit_word_reads_on_both_sides_of_the_down_tube() {
        use crate::livery::{FLAKE, LIGHT, PINK};
        let path = format!(
            "{}/../../artwork/3dmodels/{}",
            env!("CARGO_MANIFEST_DIR"),
            crate::livery::FILE
        );
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[..4], b"glTF", "{path}: run git lfs pull");
        let m = crate::glb::read(&bytes).unwrap();
        let rider = RiderRig::from_model(&riders().0).unwrap();
        let (d, _) = configure(ProfileId::RoadAero, &[crate::livery::FRAME_VARIANT]);
        let f = Frame::new(&d, &rider);
        // Along the down tube's own line.
        let shape = frame::FrameShape::new(frame::lines(ProfileId::RoadAero, true), &d, &f);
        let tube = shape.down_tube();
        let (a, b) = (tube.frame(0.0).0, tube.frame(1.0).0);
        let up_tube = (tube.frame(0.7).0 - tube.frame(0.3).0).normalize();
        let up = (Vec3::Y - up_tube * up_tube.y).normalize();
        let root = m.node(ROOT).unwrap();
        // The triangles of `slot` over the down tube (not the fork's or the
        // unicorn's): near its axis, between its ends.
        let tris = |slot: &str| -> Vec<[Vec3; 3]> {
            m.nodes[root]
                .primitives
                .iter()
                .filter(|p| m.materials[p.material].name == slot)
                .flat_map(|p| {
                    p.indices
                        .as_chunks::<3>()
                        .0
                        .iter()
                        .map(|t| [0, 1, 2].map(|i| Vec3::from(p.positions[t[i] as usize])))
                })
                .collect()
        };
        let on_tube = |t: &[Vec3; 3]| {
            t.iter().all(|v| {
                let along = (*v - a).dot(up_tube);
                let off = (*v - a - up_tube * along).length();
                (0.1..0.9).contains(&(along / a.distance(b))) && off < 0.08
            })
        };
        let paint = tris(FLAKE);
        let (fill, line) = crate::livery::lettering(1.0, 1.0);
        for (slot, flat) in [(PINK, &fill), (LIGHT, &line)] {
            // The word as drawn: its area over the length (then the height)
            // in twelve bins.
            let bins = |pieces: &[([f32; 3], f32)]| -> [f32; 12] {
                let lo = pieces.iter().flat_map(|p| p.0).fold(f32::MAX, f32::min);
                let hi = pieces.iter().flat_map(|p| p.0).fold(f32::MIN, f32::max);
                let total: f32 = pieces.iter().map(|p| p.1).sum();
                let mut out = [0.0; 12];
                for (u, area) in pieces {
                    let c = (u[0] + u[1] + u[2]) / 3.0;
                    let k = ((c - lo) / (hi - lo) * 12.0) as usize;
                    out[k.min(11)] += area / total;
                }
                out
            };
            let drawn = |axis: usize| {
                let pieces: Vec<_> = flat
                    .tris
                    .iter()
                    .map(|t| {
                        let p = t.map(|i| flat.pts[i as usize]);
                        let area = (p[1] - p[0]).perp_dot(p[2] - p[0]).abs();
                        (p.map(|v| v[axis]), area)
                    })
                    .collect();
                bins(&pieces)
            };
            let off = |a: &[f32; 12], b: &[f32; 12]| -> f32 {
                a.iter().zip(b).map(|(x, y)| (x - y).abs()).sum()
            };
            for side in [-1.0f32, 1.0] {
                let word: Vec<[Vec3; 3]> = tris(slot)
                    .into_iter()
                    .filter(|t| on_tube(t) && t.iter().all(|v| v.x * side > 0.0))
                    .collect();
                assert!(word.len() > 200, "{slot} at {side}: {}", word.len());
                for t in &word {
                    // (Slivers under 0.05 mm² or 0.03 mm wide have no
                    // direction of their own in the file's rounded
                    // coordinates.)
                    let n = (t[1] - t[0]).cross(t[2] - t[0]);
                    let long = (0..3)
                        .map(|i| t[i].distance(t[(i + 1) % 3]))
                        .fold(0.0f32, f32::max);
                    if n.length() < 1e-7 || n.length() < 3e-5 * long {
                        continue;
                    }
                    let n = n.normalize();
                    let c = (t[0] + t[1] + t[2]) / 3.0;
                    assert!(n.x * side > 0.0, "{slot} at {side}: faces in at {c}");
                    // The paint under it: the facet its normal's line meets.
                    let lift = paint
                        .iter()
                        .filter_map(|q| {
                            let m = (q[1] - q[0]).cross(q[2] - q[0]).normalize();
                            let d = m.dot(n);
                            if d < 0.3 {
                                return None;
                            }
                            let h = (c - q[0]).dot(m) / d;
                            let at = c - n * h;
                            // (0.03 mm over the facet's edge: the rounding.)
                            let inside = (0..3).all(|i| {
                                let e = q[(i + 1) % 3] - q[i];
                                e.cross(at - q[i]).dot(m) > -3e-5 * e.length()
                            });
                            (inside && h.abs() < 0.01).then_some(h)
                        })
                        .fold(f32::MAX, f32::min);
                    assert!(
                        (0.00025..0.002).contains(&lift),
                        "{slot} at {side}: {lift} above the paint at {c}"
                    );
                }
                // Seen from that side: the reader's right is the front (−Z)
                // on the right, the rear on the left.
                let right = up_tube * side;
                for (axis, dir) in [(0, right), (1, up)] {
                    let pieces: Vec<_> = word
                        .iter()
                        .map(|t| {
                            let area = (t[1] - t[0]).cross(t[2] - t[0]).length();
                            (t.map(|v| (v - a).dot(dir)), area)
                        })
                        .collect();
                    let (want, got) = (drawn(axis), bins(&pieces));
                    let mut mirrored = want;
                    mirrored.reverse();
                    let (d, dm) = (off(&got, &want), off(&got, &mirrored));
                    assert!(
                        d < dm,
                        "{slot} at {side}, axis {axis}: {d} vs mirrored {dm}"
                    );
                }
            }
        }
    }

    /// The "newk it" wheels in the shipped file (as the rider sees them):
    /// the whole hub body – shell, flanges, axle ends – green anodised and
    /// every spoke black, nothing of the hub body or the spokes left in
    /// bare metal (only the cassette and the rotors are); the other bikes'
    /// wheels keep their metal hubs and spokes (user, 2026-12-21).
    #[test]
    fn the_newkit_hubs_are_green_and_its_spokes_black() {
        use crate::livery::{ANODISED, SPOKE_BLACK};
        let read = |file: &str| {
            let path = format!(
                "{}/../../artwork/3dmodels/{file}",
                env!("CARGO_MANIFEST_DIR")
            );
            let bytes = std::fs::read(&path).unwrap();
            assert_eq!(&bytes[..4], b"glTF", "{path}: run git lfs pull");
            crate::glb::read(&bytes).unwrap()
        };
        // The vertices of `slot` on `node` (hub-local: x along the axle,
        // the radius from it).
        let verts = |m: &Model, node: &str, slot: &str| -> Vec<Vec3> {
            let n = m.node(node).unwrap();
            m.nodes[n]
                .primitives
                .iter()
                .filter(|p| m.materials[p.material].name == slot)
                .flat_map(|p| p.positions.iter().map(|v| Vec3::from(*v)))
                .collect()
        };
        let radial = |v: &Vec3| glam::Vec2::new(v.y, v.z).length();
        let m = read(crate::livery::FILE);
        let (d, _) = configure(ProfileId::RoadAero, &[crate::livery::FRAME_VARIANT]);
        for node in [WHEEL_FRONT, WHEEL_REAR] {
            let green = verts(&m, node, ANODISED);
            // The shell end to end with the axle ends, and both flanges.
            let x = green.iter().map(|v| v.x);
            assert!(
                x.clone().fold(f32::MAX, f32::min) < -0.055,
                "{node}: hub shell"
            );
            assert!(x.fold(f32::MIN, f32::max) > 0.055, "{node}: hub shell");
            for s in wheel::flanges(node == WHEEL_REAR) {
                assert!(
                    green.iter().any(|v| (v.x - s).abs() < 0.003
                        && (radial(v) - wheel::flange_r(&d, node == WHEEL_REAR)).abs() < 1e-3),
                    "{node}: the flange at {s} is not green"
                );
            }
            // 24 spokes of three sides, black, reaching the rim.
            let black = verts(&m, node, SPOKE_BLACK);
            assert!(
                black.len() >= 24 * 6,
                "{node}: {} spoke vertices",
                black.len()
            );
            assert!(
                black.iter().any(|v| radial(v) > 0.25),
                "{node}: spokes reach the rim"
            );
            // Bare metal only for the cassette and the rotor: nothing in
            // the hub's middle, no spoke.
            for v in verts(&m, node, "metal") {
                assert!(
                    !(v.x.abs() < 0.025 && radial(&v) < 0.03),
                    "{node}: metal hub body at {v}"
                );
                assert!(radial(&v) < 0.1, "{node}: a metal spoke at {v}");
            }
        }
        for p in ProfileId::ALL {
            let m = read(crate::export::bike_file(p));
            for node in [WHEEL_FRONT, WHEEL_REAR] {
                let names = slot_names(&m, node);
                assert!(
                    !names.iter().any(|n| n == SPOKE_BLACK || n == ANODISED),
                    "{p:?} {node}: {names:?}"
                );
            }
        }
    }

    /// Regression (the critic's pictures of BK2): a seat stay ran across the
    /// "w" of the rear rim's word. In the model's rest position no blade
    /// and no stay crosses a rim's word, seen from either side.
    #[test]
    fn nothing_crosses_the_words_on_the_newkit_rims() {
        let r = riders().0;
        let fitted = [crate::livery::FRAME_VARIANT];
        let (d, kit) = configure(ProfileId::RoadAero, &fitted);
        let f = Frame::new(
            &design(ProfileId::RoadAero),
            &RiderRig::from_model(&r).unwrap(),
        );
        let shape =
            frame::FrameShape::new(frame::lines(ProfileId::RoadAero, kit.newkit_frame), &d, &f);
        for (hub, rear) in [(f.front_hub, false), (f.rear_hub, true)] {
            let m = wheel::Measures::new(&d);
            let mut p = Parts::new();
            crate::livery::rim_wall(&mut p, hub, m.wall_foot, m.wall_top, rear);
            let middle = crate::livery::rim_word_at(rear);
            let word: Vec<Vec3> = p
                .shapes()
                .flat_map(|(_, s)| s.positions.iter().copied())
                .filter(|v| {
                    let v = *v - hub;
                    // (The panel is opposite.)
                    v.y * middle.cos() + v.z * middle.sin() > 0.0
                })
                .collect();
            assert!(word.len() > 100);
            let mut across: Vec<&surface::Tube> = Vec::new();
            if rear {
                across.extend(shape.seat_stays());
                across.extend(shape.chain_stays());
            } else {
                across.push(shape.blades());
                across.push(shape.down_tube());
            }
            for t in across {
                for i in 0..=200 {
                    let (c, _, _, s) = t.frame(i as f32 / 200.0);
                    let c = c.with_x(0.0);
                    let near = word
                        .iter()
                        .map(|v| v.with_x(0.0).distance(c))
                        .fold(f32::MAX, f32::min);
                    assert!(
                        near > s.f.max(s.r) + 0.004,
                        "rear {rear}: {:.1} mm from a tube at {c}",
                        near * 1e3
                    );
                }
            }
        }
    }

    /// Regression (the critic's pictures of BK2): the folding bike's rack
    /// ended in the air beside the seat tube. Its front stays end in lugs
    /// that stand on it.
    #[test]
    fn the_folding_rack_is_fixed_to_the_seat_tube() {
        let r = riders().0;
        let (d, _) = configure(ProfileId::Folding, &[]);
        let f = Frame::new(
            &design(ProfileId::Folding),
            &RiderRig::from_model(&r).unwrap(),
        );
        let shape = frame::FrameShape::new(frame::lines(ProfileId::Folding, false), &d, &f);
        let mut p = Parts::new();
        folding_extras(&mut p, &d, &f, Level::Close);
        for side in [-1.0f32, 1.0] {
            let (mut inside, mut outside) = (false, false);
            for v in &p.slot("frame").positions {
                if v.x * side <= 0.0 {
                    continue;
                }
                let (e, _) = shape.seat_tube().distance(*v);
                inside |= e < -0.0005;
                outside |= (0.001..0.008).contains(&e);
            }
            assert!(inside && outside, "side {side}: the rack's lug");
        }
    }

    /// Unknown ids, "stock" and variants for another bike type change
    /// nothing; the last variant of a slot wins; all slots at once build.
    #[test]
    fn build_with_ignores_what_does_not_fit() {
        let (r, low) = riders();
        let bytes = |p, v: &[&str]| crate::glb::write(&build_with(p, &r, &low, v));
        let mtb = crate::glb::write(&build(ProfileId::Mountain, &r, &low));
        assert_eq!(
            bytes(
                ProfileId::Mountain,
                &["stock", "jetpack", "wheel-carbon-45", "cockpit-extensions"]
            ),
            mtb
        );
        assert_eq!(
            bytes(
                ProfileId::Road,
                &["wheel-carbon-45", "wheel-alloy-training"]
            ),
            bytes(ProfileId::Road, &["wheel-alloy-training"])
        );
        for p in ProfileId::ALL {
            let all: Vec<&str> = VARIANTS
                .iter()
                .filter(|v| v.fits.contains(&p.bike()))
                .map(|v| v.id)
                .collect();
            let m = build_with(p, &r, &low, &all);
            let far = m.triangles_below(m.node(LOD1));
            assert!(m.triangles() - far < 14_000, "{p:?}");
            assert!(BikeRig::from_model(&m).is_ok());
        }
    }

    /// The folding bike's front fender sits behind the fork over the
    /// wheel's rear-upper quarter (user report 2026-12-12), its centre
    /// behind the axle, only a short lip ahead of the crown; the rear one
    /// likewise reaches behind its axle.
    #[test]
    fn the_folding_front_fender_covers_the_wheels_rear_upper_quarter() {
        let (a0, a1) = FOLDING_FRONT_FENDER;
        assert!(a0 < 0.0 && a0 > -0.6, "short lip ahead of the crown");
        assert!(a1 > 1.8 && a1 < 2.4, "down to about 4 o'clock");
        assert!((a0 + a1) / 2.0 > 0.5, "centre behind the axle");
        let (b0, b1) = FOLDING_REAR_FENDER;
        assert!(b0 < 0.0 && b1 > 1.5);
        // The strip's vertices really lie behind the front hub (+Z).
        let mut s = Shape::default();
        arc_strip(&mut s, Vec3::ZERO, 0.27, a0, a1, 0.03, 0.0035, 18);
        let (mut front, mut back) = (0, 0);
        for v in &s.positions {
            if v.z < 0.0 { front += 1 } else { back += 1 }
        }
        assert!(back > 2 * front, "{back} vs {front}");
    }

    /// The folding bike of the user's photo (2026-11-28, spec 2.5.1): its
    /// fold hinge, the photo's colours in the file (sky-blue frame, hot
    /// pink tyres, grips and pedals, chrome), 20-inch wheels, a high
    /// swept-back bar held like a flat bar, within the bike budgets.
    #[test]
    fn the_folding_bike_has_its_hinge_colours_and_small_wheels() {
        let (r, low) = riders();
        let m = build(ProfileId::Folding, &r, &low);
        assert!(m.node(FOLD_HINGE).is_some());
        let colour = |name: &str| {
            m.materials
                .iter()
                .find(|x| x.name == name)
                .unwrap_or_else(|| panic!("{name}"))
                .color
        };
        assert_eq!(colour("frame"), crate::model::srgb(0x6FB3E0));
        assert_eq!(colour("tyre_colour"), crate::model::srgb(0xFF3FAE));
        assert_eq!(colour("grip"), crate::model::srgb(0xFF3FAE));
        assert!(m.materials.iter().any(|x| x.name == "chrome"));
        // No black tyres, no decal lettering.
        assert!(m.materials.iter().all(|x| x.name != "decal"));
        let rig = BikeRig::from_model(&m).unwrap();
        assert!((rig.wheel_radius - 0.247).abs() < 1e-3);
        // Held like a flat bar: one grip, high and close to the saddle.
        assert!(rig.hood_bodies.is_none() && !rig.aero_bars);
        assert_eq!(rig.hoods, rig.drops);
        let road = super::rig(ProfileId::Road);
        let grip_y = rig.hoods[0].y - rig.saddle.y;
        assert!(grip_y > road.hoods[0].y - road.saddle.y + 0.05, "{grip_y}");
        let (all, far) = (m.triangles(), m.triangles_below(m.node(LOD1)));
        assert!(all <= 15_000 && far <= 4_000, "{all} {far}");
    }
}
