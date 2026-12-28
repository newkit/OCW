//! The bikes' frames and forks (spec 14 Phase 15, 15T *Frames and
//! forks*): one table of lines per bike ([`FrameLines`], as the cars have
//! theirs), swept into tubes that flow into each other ([`super::surface`]).
//!
//! The tables hold shapes only. The bikes' geometry – hubs, bottom
//! bracket, head tube axis, saddle – is [`Frame`]'s and stays where it is:
//! the rider sits, pedals and steers as before. All shapes are our own and
//! generic.

use std::collections::BTreeMap;
use std::f32::consts::{PI, TAU};
use std::sync::{Arc, Mutex, PoisonError};

use glam::{Quat, Vec3};
use ocw_core::ProfileId;

use super::surface::{Body, Clear, End, Grid, Net, Sec, Sweep, Tube, grid, oval, round, sec};
use super::wheel::{corner, turn_solid};
use super::{Design, Frame, Kit, Level};
use crate::finish::Finish;
use crate::mesh::{Parts, Shape};

/// A top tube: its sections at the seat tube, in the middle and at the head
/// tube; how far below the head tube's upper end it meets the steering axis
/// (m); its line's points (share, m upwards).
type TopTube = ([Sec; 3], f32, &'static [[f32; 2]]);

/// A bike's frame and fork as lines: sections (half widths and depths in
/// millimetres, [`sec`]) along each tube and where the tubes meet.
pub struct FrameLines {
    /// The head tube's section at its lower end, its waist and its top.
    pub head: [Sec; 3],
    /// The down tube's at the bottom bracket, in the middle (it keeps this
    /// one from a quarter to three quarters) and at the head tube.
    pub down: [Sec; 3],
    /// Where the down tube's line starts, up the seat tube from the bottom
    /// bracket, and meets the steering axis, up from the head tube's lower
    /// end (m).
    pub down_from: f32,
    pub down_at: f32,
    /// Points of its line beside the straight one: (share from the bottom
    /// bracket, m to the front).
    pub down_path: &'static [[f32; 2]],
    /// The top tube's at the seat tube, in the middle, at the head tube;
    /// where it meets the steering axis, below the head tube's upper end;
    /// its line (m upwards). `None`: a step-through.
    pub top: Option<TopTube>,
    /// The seat tube's at the bottom bracket, in the middle, at the top;
    /// the top tube's height on it (m from the bottom bracket); how far it
    /// stands over it.
    pub seat: [Sec; 3],
    pub cluster: f32,
    pub stub: f32,
    /// The seat tube's rear follows the rear wheel at this gap (m).
    pub hug: Option<f32>,
    /// The bottom bracket shell's radius (m).
    pub shell: f32,
    /// The chain stays' section at the bracket, in the middle, at the
    /// dropout; how far out they pass the tyre; how far they drop below the
    /// straight line, left and right (m).
    pub chain: [Sec; 3],
    pub chain_x: f32,
    pub chain_drop: [f32; 2],
    /// The seat stays' at the seat tube, in the middle, at the dropout;
    /// where they start on it (m); how far out they pass the tyre; how far
    /// they bow to the rear.
    pub stays: [Sec; 3],
    pub stays_at: f32,
    pub stays_x: f32,
    pub stays_bow: f32,
    /// The fork's section in the crown, half-way down, at the dropout (its
    /// width: how thick the blade is seen from the front); how far out the
    /// blades leave the crown.
    pub fork: [Sec; 3],
    pub fork_x: f32,
    /// The room round the tyres (m): over it and beside it.
    pub room: [f32; 2],
    /// The fillets (m): the main tubes, the stays, the fork's crown.
    pub fillet: [f32; 3],
    /// Metal tubes with a weld bead this thick instead of a fillet (m).
    pub bead: Option<f32>,
    /// A clamp round the seat tube's top (else the post is held inside).
    pub collar: bool,
    /// The seat post's section.
    pub post: Sec,
    /// How far the group and the far level's rows may leave the tubes (m):
    /// what the bike's old triangle count allows.
    pub off: [f32; 2],
}

/// Aero road: deep cut-off airfoils, the seat tube cut out round the rear
/// wheel, stays dropped low, a D-shaped post.
const AERO: FrameLines = FrameLines {
    head: [
        sec(26.0, 29.0, 31.0, 2.0, 2.6, 0.1),
        sec(18.5, 29.0, 33.0, 2.0, 2.6, 0.1),
        sec(22.0, 25.0, 30.0, 2.0, 2.6, 0.1),
    ],
    down: [
        sec(26.0, 21.0, 20.0, 2.4, 2.8, 0.0),
        sec(20.0, 31.0, 37.0, 2.1, 3.4, 0.14),
        sec(16.0, 27.0, 31.0, 2.1, 3.0, 0.12),
    ],
    down_from: 0.0,
    down_at: 0.042,
    down_path: &[],
    top: Some((
        [
            sec(10.5, 12.0, 17.0, 2.6, 2.6, 0.1),
            sec(15.5, 13.0, 19.0, 3.2, 2.6, 0.1),
            sec(15.0, 14.0, 22.0, 2.6, 2.6, 0.1),
        ],
        0.032,
        &[],
    )),
    seat: [
        sec(20.0, 20.0, 20.0, 2.3, 2.6, 0.0),
        sec(13.5, 27.0, 40.0, 2.1, 3.4, 0.1),
        sec(14.0, 21.0, 21.0, 2.1, 4.0, 0.0),
    ],
    cluster: 0.5,
    stub: 0.022,
    hug: Some(0.0065),
    shell: 0.0235,
    chain: [
        sec(9.0, 17.0, 17.0, 2.6, 2.6, 0.0),
        sec(7.0, 11.0, 11.0, 2.6, 2.6, 0.0),
        sec(3.4, 9.0, 9.0, 2.4, 2.4, 0.0),
    ],
    chain_x: 0.0290,
    chain_drop: [0.0, 0.004],
    stays: [
        sec(6.0, 15.0, 13.0, 2.2, 2.6, 0.1),
        sec(5.8, 11.0, 12.0, 2.1, 2.8, 0.15),
        sec(3.4, 9.0, 9.0, 2.2, 2.2, 0.0),
    ],
    stays_at: 0.335,
    stays_x: 0.0265,
    stays_bow: 0.0,
    fork: [
        sec(14.0, 25.0, 25.0, 2.2, 2.6, 0.0),
        sec(7.0, 19.0, 23.0, 2.1, 3.0, 0.15),
        sec(4.0, 11.0, 11.0, 2.2, 2.2, 0.0),
    ],
    fork_x: 0.0330,
    room: [0.0055, 0.0050],
    fillet: [0.034, 0.020, 0.022],
    bead: None,
    collar: false,
    post: sec(11.3, 16.8, 14.8, 2.1, 4.5, 0.0),
    off: [0.003, 0.010],
};

/// Climbing: slim round tubes that grow oval at the bracket, a top tube
/// that hardly slopes, pencil stays running into the seat cluster.
const CLIMBING: FrameLines = FrameLines {
    head: [round(24.5), round(18.5), round(20.5)],
    down: [
        sec(25.0, 19.0, 19.0, 2.3, 2.3, 0.0),
        oval(19.0, 19.0, 2.0),
        oval(15.5, 20.0, 2.0),
    ],
    down_from: 0.0,
    down_at: 0.036,
    down_path: &[],
    top: Some((
        [
            oval(12.5, 13.0, 2.0),
            oval(14.0, 13.5, 2.0),
            oval(14.5, 16.0, 2.0),
        ],
        0.030,
        &[],
    )),
    seat: [oval(20.0, 17.0, 2.1), round(15.8), round(16.5)],
    cluster: 0.545,
    stub: 0.018,
    hug: None,
    shell: 0.0225,
    chain: [
        oval(8.0, 12.0, 2.2),
        oval(6.4, 8.0, 2.0),
        oval(3.2, 8.0, 2.0),
    ],
    chain_x: 0.0275,
    chain_drop: [0.0, 0.0],
    stays: [oval(6.5, 7.5, 2.0), round(5.2), oval(3.2, 7.0, 2.0)],
    stays_at: 0.532,
    stays_x: 0.0240,
    stays_bow: 0.0,
    fork: [
        oval(12.0, 19.0, 2.1),
        sec(6.6, 13.0, 14.0, 2.0, 2.2, 0.0),
        oval(3.8, 8.5, 2.0),
    ],
    fork_x: 0.0310,
    room: [0.0065, 0.0050],
    fillet: [0.026, 0.016, 0.020],
    bead: None,
    collar: true,
    post: round(13.4),
    off: [0.003, 0.009],
};

/// Endurance: a tall head tube, a sloping top tube flattened towards the
/// seat, thin seat stays that bow back like leaf springs.
const ENDURANCE: FrameLines = FrameLines {
    head: [
        oval(26.0, 27.0, 2.1),
        oval(20.0, 22.5, 2.1),
        oval(21.5, 23.0, 2.1),
    ],
    down: [
        sec(27.0, 20.5, 20.0, 2.5, 2.5, 0.0),
        sec(23.0, 23.0, 23.0, 2.7, 2.7, 0.0),
        sec(17.0, 25.0, 25.0, 2.2, 2.2, 0.0),
    ],
    down_from: 0.0,
    down_at: 0.040,
    down_path: &[],
    top: Some((
        [
            sec(14.0, 8.0, 9.0, 2.6, 2.6, 0.0),
            sec(16.5, 11.0, 13.0, 2.6, 2.6, 0.0),
            sec(16.0, 17.0, 19.0, 2.3, 2.3, 0.0),
        ],
        0.036,
        &[[0.45, 0.008], [0.72, 0.009]],
    )),
    seat: [
        sec(22.0, 19.0, 19.0, 2.4, 2.4, 0.0),
        oval(16.0, 16.5, 2.1),
        round(16.8),
    ],
    cluster: 0.455,
    stub: 0.026,
    hug: None,
    shell: 0.0235,
    chain: [
        oval(8.6, 16.0, 2.6),
        oval(7.0, 10.0, 2.4),
        oval(3.4, 9.0, 2.2),
    ],
    chain_x: 0.0290,
    chain_drop: [0.004, 0.006],
    stays: [
        oval(9.0, 7.0, 2.6),
        oval(9.0, 4.2, 2.8),
        oval(3.6, 7.5, 2.2),
    ],
    stays_at: 0.425,
    stays_x: 0.0300,
    stays_bow: 0.030,
    fork: [
        oval(13.0, 22.0, 2.2),
        sec(7.4, 15.0, 16.0, 2.1, 2.5, 0.0),
        oval(4.0, 9.5, 2.1),
    ],
    fork_x: 0.0335,
    room: [0.0085, 0.0065],
    fillet: [0.030, 0.018, 0.022],
    bead: None,
    collar: true,
    post: round(13.6),
    off: [0.003, 0.009],
};

/// Time trial: very deep sections, a level top tube, the seat tube round
/// the wheel from the bracket to the stays.
const TT: FrameLines = FrameLines {
    head: [
        sec(23.0, 34.0, 38.0, 1.9, 2.8, 0.15),
        sec(17.0, 37.0, 42.0, 1.9, 2.8, 0.15),
        sec(19.0, 33.0, 38.0, 1.9, 2.8, 0.15),
    ],
    down: [
        sec(24.0, 21.0, 20.0, 2.2, 2.6, 0.0),
        sec(17.5, 36.0, 50.0, 1.9, 3.4, 0.2),
        sec(14.0, 30.0, 42.0, 1.9, 3.0, 0.2),
    ],
    down_from: 0.0,
    down_at: 0.050,
    down_path: &[],
    top: Some((
        [
            sec(10.0, 14.0, 24.0, 2.4, 2.4, 0.2),
            sec(13.5, 14.0, 25.0, 2.6, 2.4, 0.2),
            sec(13.0, 15.0, 28.0, 2.4, 2.4, 0.2),
        ],
        0.050,
        &[],
    )),
    seat: [
        sec(19.0, 20.5, 20.0, 2.0, 2.6, 0.0),
        sec(13.0, 36.0, 60.0, 1.9, 3.4, 0.15),
        sec(13.0, 30.0, 32.0, 1.9, 3.8, 0.1),
    ],
    cluster: 0.492,
    stub: 0.030,
    hug: Some(0.0055),
    shell: 0.0235,
    chain: [
        sec(9.0, 20.0, 20.0, 2.6, 2.6, 0.0),
        sec(6.6, 14.0, 14.0, 2.6, 2.6, 0.0),
        sec(3.4, 10.0, 10.0, 2.4, 2.4, 0.0),
    ],
    chain_x: 0.0285,
    chain_drop: [0.0, 0.002],
    stays: [
        sec(5.5, 19.0, 17.0, 2.0, 2.8, 0.1),
        sec(5.4, 14.0, 17.0, 1.9, 3.0, 0.2),
        sec(3.4, 10.0, 10.0, 2.2, 2.2, 0.0),
    ],
    stays_at: 0.315,
    stays_x: 0.0250,
    stays_bow: 0.0,
    fork: [
        sec(12.0, 31.0, 31.0, 2.0, 2.6, 0.0),
        sec(6.0, 25.0, 31.0, 1.9, 3.2, 0.2),
        sec(3.8, 13.0, 15.0, 2.0, 2.4, 0.0),
    ],
    fork_x: 0.0300,
    room: [0.0050, 0.0050],
    fillet: [0.028, 0.020, 0.020],
    bead: None,
    collar: false,
    post: sec(10.6, 26.1, 23.1, 1.9, 4.0, 0.1),
    off: [0.0045, 0.012],
};

/// Gravel: stout tubes, room for wide tyres, the drive side's chain stay
/// dropped below the chain, a flattened top tube.
const GRAVEL: FrameLines = FrameLines {
    head: [
        oval(27.0, 28.0, 2.1),
        oval(21.0, 23.5, 2.1),
        oval(23.0, 24.0, 2.1),
    ],
    down: [
        sec(28.0, 21.0, 20.5, 2.6, 2.6, 0.0),
        sec(24.0, 25.0, 25.0, 2.9, 2.9, 0.0),
        sec(18.0, 27.0, 27.0, 2.3, 2.3, 0.0),
    ],
    down_from: 0.0,
    down_at: 0.045,
    down_path: &[],
    top: Some((
        [
            sec(14.5, 10.0, 12.0, 2.8, 2.6, 0.0),
            sec(18.5, 11.0, 14.0, 3.0, 2.6, 0.0),
            sec(17.5, 16.0, 20.0, 2.5, 2.4, 0.0),
        ],
        0.034,
        &[],
    )),
    seat: [
        sec(24.0, 20.0, 20.0, 2.5, 2.5, 0.0),
        oval(16.8, 17.5, 2.2),
        round(17.2),
    ],
    cluster: 0.445,
    stub: 0.028,
    hug: None,
    shell: 0.0240,
    chain: [
        oval(7.6, 17.0, 2.8),
        oval(7.2, 11.0, 2.6),
        oval(3.6, 9.5, 2.2),
    ],
    chain_x: 0.0370,
    chain_drop: [0.010, 0.036],
    stays: [
        oval(8.0, 9.5, 2.3),
        oval(6.6, 8.0, 2.3),
        oval(3.6, 8.5, 2.1),
    ],
    stays_at: 0.395,
    stays_x: 0.0370,
    stays_bow: 0.0,
    fork: [
        oval(14.0, 24.0, 2.3),
        sec(8.4, 17.0, 19.0, 2.2, 2.6, 0.0),
        oval(4.2, 11.0, 2.1),
    ],
    fork_x: 0.0400,
    room: [0.0110, 0.0085],
    fillet: [0.030, 0.018, 0.026],
    bead: None,
    collar: true,
    post: round(13.6),
    off: [0.0025, 0.009],
};

/// Mountain hardtail: shaped alloy tubes welded together, the down tube
/// kinked below the fork's crown, the top tube sloping steeply.
const HARDTAIL: FrameLines = FrameLines {
    head: [round(28.0), round(24.0), round(25.0)],
    down: [
        sec(31.0, 23.0, 21.0, 3.2, 3.2, 0.0),
        sec(26.0, 26.0, 26.0, 2.8, 2.8, 0.0),
        sec(22.0, 29.0, 29.0, 2.3, 2.3, 0.0),
    ],
    down_from: 0.0,
    down_at: 0.036,
    down_path: &[[0.25, 0.010], [0.5, 0.021], [0.70, 0.031], [0.86, 0.026]],
    top: Some((
        [
            sec(15.0, 14.0, 14.0, 2.3, 2.3, 0.0),
            sec(20.0, 13.5, 14.5, 2.8, 2.6, 0.0),
            sec(20.0, 20.0, 20.0, 2.4, 2.4, 0.0),
        ],
        0.030,
        &[[0.25, -0.005], [0.5, -0.004], [0.75, 0.007]],
    )),
    seat: [
        sec(20.0, 19.0, 19.0, 2.2, 2.2, 0.0),
        round(17.2),
        round(18.0),
    ],
    cluster: 0.385,
    stub: 0.036,
    hug: None,
    shell: 0.0245,
    chain: [
        oval(6.0, 17.0, 3.0),
        oval(8.4, 11.0, 2.5),
        oval(3.8, 11.0, 2.2),
    ],
    chain_x: 0.0405,
    chain_drop: [0.010, 0.018],
    stays: [
        oval(8.0, 9.0, 2.2),
        oval(7.2, 8.4, 2.3),
        oval(3.8, 9.0, 2.1),
    ],
    stays_at: 0.352,
    stays_x: 0.0440,
    stays_bow: 0.012,
    fork: [
        sec(17.0, 22.0, 22.0, 2.6, 2.6, 0.0),
        round(21.5),
        round(19.0),
    ],
    fork_x: 0.0670,
    room: [0.0110, 0.0080],
    fillet: [0.006, 0.008, 0.026],
    bead: Some(0.0034),
    collar: true,
    post: round(13.6),
    off: [0.002, 0.013],
};

/// The folding bike: one oval main beam with a hinge, a long seat tube,
/// thin round stays, a unicrown fork – brazed steel.
const FOLDING: FrameLines = FrameLines {
    head: [round(20.0), round(18.6), round(20.0)],
    down: [
        sec(19.0, 25.0, 25.0, 2.2, 2.2, 0.0),
        sec(20.5, 28.0, 28.0, 2.3, 2.3, 0.0),
        sec(18.0, 30.0, 30.0, 2.2, 2.2, 0.0),
    ],
    down_from: 0.120,
    down_at: 0.051,
    down_path: &[[0.3, 0.007], [0.7, 0.007]],
    top: None,
    seat: [round(18.0), round(17.2), round(17.4)],
    cluster: super::FOLDING_SEAT_TUBE - 0.022,
    stub: 0.022,
    hug: None,
    shell: 0.0215,
    chain: [oval(7.6, 10.0, 2.0), round(8.0), oval(3.4, 9.0, 2.0)],
    chain_x: 0.0350,
    chain_drop: [0.0, 0.0],
    stays: [round(6.6), round(6.4), oval(3.2, 8.0, 2.0)],
    stays_at: 0.392,
    stays_x: 0.0440,
    stays_bow: 0.0,
    fork: [oval(12.5, 14.0, 2.0), round(10.5), oval(4.0, 8.5, 2.0)],
    fork_x: 0.0420,
    room: [0.0270, 0.0115],
    fillet: [0.012, 0.010, 0.014],
    bead: Some(0.0024),
    collar: true,
    post: round(13.6),
    off: [0.002, 0.009],
};

/// The "newk it" frame (the user's design): the aero bike's with a waisted
/// head tube that runs into round fork shoulders, a flat-sided down tube
/// for its name, a slim top tube sloping to a small seat cluster and slim
/// stays that start right below it.
const NEWKIT: FrameLines = FrameLines {
    head: [
        sec(28.0, 28.0, 32.0, 2.0, 2.4, 0.0),
        sec(20.0, 24.0, 30.0, 2.0, 2.4, 0.0),
        sec(22.5, 24.0, 28.0, 2.0, 2.4, 0.0),
    ],
    down: [
        sec(27.0, 21.0, 20.5, 2.5, 2.7, 0.0),
        sec(21.5, 34.0, 36.0, 2.7, 3.2, 0.0),
        sec(17.5, 29.0, 32.0, 2.3, 2.7, 0.0),
    ],
    down_from: 0.0,
    down_at: 0.044,
    down_path: &[],
    top: Some((
        [
            sec(11.0, 11.0, 13.0, 2.8, 2.6, 0.0),
            sec(15.5, 11.0, 15.0, 3.2, 2.6, 0.0),
            sec(16.0, 14.0, 21.0, 2.6, 2.6, 0.0),
        ],
        0.035,
        &[],
    )),
    seat: [
        sec(21.0, 20.5, 20.0, 2.4, 2.6, 0.0),
        sec(14.0, 20.0, 23.0, 2.1, 3.2, 0.0),
        sec(14.5, 17.0, 17.0, 2.1, 2.6, 0.0),
    ],
    cluster: 0.45,
    stub: 0.030,
    hug: Some(0.0070),
    shell: 0.0240,
    chain: [
        sec(9.0, 17.0, 17.0, 2.8, 2.8, 0.0),
        sec(7.2, 12.5, 12.5, 2.8, 2.8, 0.0),
        sec(3.6, 9.5, 9.5, 2.4, 2.4, 0.0),
    ],
    chain_x: 0.0295,
    chain_drop: [0.0, 0.004],
    stays: [
        sec(5.8, 11.0, 11.0, 2.2, 2.4, 0.0),
        sec(5.8, 8.5, 9.5, 2.1, 2.6, 0.0),
        sec(3.6, 8.5, 8.5, 2.2, 2.2, 0.0),
    ],
    stays_at: 0.418,
    stays_x: 0.0265,
    stays_bow: 0.0,
    fork: [
        sec(14.0, 24.0, 24.0, 2.1, 2.4, 0.0),
        sec(8.0, 17.0, 20.0, 2.1, 2.8, 0.0),
        sec(4.2, 11.0, 11.0, 2.2, 2.2, 0.0),
    ],
    fork_x: 0.0340,
    room: [0.0060, 0.0055],
    fillet: [0.038, 0.020, 0.026],
    bead: None,
    collar: false,
    post: sec(11.6, 14.1, 13.1, 2.1, 3.4, 0.0),
    off: [0.0027, 0.009],
};

/// The lines of `profile`'s bike; `newkit`: the "newk it" frameset.
pub fn lines(profile: ProfileId, newkit: bool) -> &'static FrameLines {
    if newkit {
        return &NEWKIT;
    }
    match profile {
        ProfileId::Road => &ENDURANCE,
        ProfileId::RoadAero => &AERO,
        ProfileId::RoadClimbing => &CLIMBING,
        ProfileId::TimeTrial => &TT,
        ProfileId::Gravel => &GRAVEL,
        ProfileId::Mountain => &HARDTAIL,
        ProfileId::Folding => &FOLDING,
    }
}

/// Which part of the frame a tube is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Part {
    Head,
    Down,
    Top,
    Seat,
    Shell,
    ChainStay,
    SeatStay,
    /// A dropout, a brake mount (the derailleur's hanger is its own part).
    Dropout,
    Mount,
    /// The bridge between the seat stays.
    Bridge,
    /// The fork: its blades with the arch of the crown, the crown under the
    /// head tube.
    Blades,
    Crown,
    /// The suspension fork: a stanchion's lug in the crown, a lower leg,
    /// the crown between the lugs, the brace over the tyre between the legs.
    Lug,
    Lower,
    Arch,
    Brace,
}

/// A tube of a body and how its mesh ends.
struct Piece {
    tube: usize,
    part: Part,
    ends: [End; 2],
}

/// A frame and its fork as surfaces.
pub struct FrameShape {
    pub lines: &'static FrameLines,
    pub frame: Body,
    pieces: Vec<Piece>,
    pub fork: Body,
    fork_pieces: Vec<Piece>,
    /// The head tube's ends on the steering axis.
    pub head: [Vec3; 2],
    /// The seat tube's top.
    pub seat_top: Vec3,
    down: usize,
    seat: usize,
}

/// The dropouts' inner and outer faces at the rear hub (from the middle).
pub const DROPOUT_REAR: [f32; 2] = [0.0675, 0.0755];
/// The fork's ends at the front hub.
pub const DROPOUT_FRONT: [f32; 2] = [0.0520, 0.0610];
/// The gap between the head tube and the fork's crown.
const CROWN_GAP: f32 = 0.0012;
/// How high the crown is under the head tube.
const CROWN: f32 = 0.034;
/// The cover on the head tube's top.
const COVER: f32 = 0.007;

/// How far over the tyre's room the middle of the seat stays' bridge is.
pub const BRIDGE: f32 = 0.0065;

/// The share of tube `t` (from outside the wheel to its hub) where its line
/// is `r` from the axle through `hub`.
pub fn share_at(t: &Tube, hub: Vec3, r: f32) -> f32 {
    let far = |s: f32| (t.frame(s).0 - hub).with_x(0.0).length();
    let (mut a, mut b) = (0.0, 1.0);
    for _ in 0..24 {
        let m = 0.5 * (a + b);
        if far(m) > r { a = m } else { b = m }
    }
    0.5 * (a + b)
}

/// Three sections along a main tube: the middle one holds from `a` to `b`.
fn along(s: &[Sec; 3], a: f32, b: f32) -> [(f32, Sec); 4] {
    [(0.0, s[0]), (a, s[1]), (b, s[1]), (1.0, s[2])]
}

/// A main tube's line from `a` to `b` with its table's points beside the
/// straight one, `out` the direction they stand off to.
fn beside(a: Vec3, b: Vec3, path: &[[f32; 2]], out: Vec3) -> Vec<Vec3> {
    let mut v = vec![a];
    v.extend(path.iter().map(|q| a.lerp(b, q[0]) + out * q[1]));
    v.push(b);
    v
}

impl FrameShape {
    pub fn new(l: &'static FrameLines, d: &Design, f: &Frame) -> Self {
        let up = -f.steer_dir;
        let fwd = f.rake_dir();
        // The crown keeps clear of the tyre; where the head tube comes down
        // too low for it, the head tube's lower end goes up.
        let radius = d.wheel_radius + l.room[0];
        let along_axis = (f.front_hub - f.head_bottom).dot(f.steer_dir);
        let off = f.fork_offset();
        let under = along_axis - (radius * radius - off * off).sqrt();
        let lift = if d.suspension {
            0.0
        } else {
            (CROWN + CROWN_GAP - under).max(0.0)
        };
        let bottom = f.head_bottom + up * lift;
        // Up to under the stem, its cover between them.
        let top = f.head_top + up * (d.spacers + 0.015 - 0.018 - COVER).min(0.030);
        let axis = |h: f32| bottom + up * h;
        let mut frame = Body::default();
        let mut pieces = Vec::new();
        let mut put = |b: &mut Body, t: Tube, part: Part, ends: [End; 2]| {
            let tube = b.add(t);
            pieces.push(Piece { tube, part, ends });
            tube
        };
        let hidden = [End::Hidden; 2];
        let kf = l.fillet[0];
        // Head tube.
        put(
            &mut frame,
            Tube::new(Sweep {
                path: &[bottom, top],
                front: fwd,
                secs: &[
                    (0.0, l.head[0]),
                    (0.14, l.head[0].lerp(&l.head[1], 0.12)),
                    (0.62, l.head[1]),
                    (0.96, l.head[2]),
                    (1.0, l.head[2]),
                ],
                k: [kf; 2],
            }),
            Part::Head,
            [End::Flat(0.0012); 2],
        );
        // Seat tube, its rear following the wheel.
        let seat_front = Vec3::new(0.0, f.seat_dir.z, -f.seat_dir.y);
        let seat_top = f.bb + f.seat_dir * (l.cluster + l.stub);
        let seat_length = l.cluster + l.stub;
        let hug = |p: Vec3, front: Vec3, mut s: Sec| {
            if let Some(gap) = l.hug {
                // From the line backwards to the wheel's circle.
                let v = p - f.rear_hub;
                let r = d.wheel_radius + gap;
                let b = v.dot(-front);
                let c = v.length_squared() - r * r;
                let q = b * b - c;
                if q > 0.0 {
                    let room = -b - q.sqrt();
                    // The nearer of the two, their corner rounded.
                    let k = 0.012;
                    let h = (k - (s.r - room).abs()).max(0.0);
                    s.r = (s.r.min(room) - h * h / (4.0 * k)).max(0.012);
                }
            }
            s
        };
        let seat_secs = [
            (0.0, l.seat[0]),
            (0.22, l.seat[1]),
            (0.66, l.seat[1]),
            ((l.cluster - 0.02) / seat_length, l.seat[2]),
            (1.0, l.seat[2]),
        ];
        let seat = put(
            &mut frame,
            Tube::shaped(
                Sweep {
                    path: &[f.bb, seat_top],
                    front: seat_front,
                    secs: &seat_secs,
                    k: [kf; 2],
                },
                hug,
            ),
            Part::Seat,
            [End::Hidden, End::Flat(0.0012)],
        );
        // Down tube (the folding bike: its main beam), the front of its
        // sections looking down and forward.
        let a = f.bb + f.seat_dir * l.down_from;
        let b = axis(l.down_at);
        let dir = (b - a).normalize();
        let front = Vec3::new(0.0, -dir.z, dir.y);
        let front = if front.y > 0.0 { -front } else { front };
        let path = beside(a, b, l.down_path, front);
        let down = put(
            &mut frame,
            Tube::new(Sweep {
                path: &path,
                front,
                secs: &along(&l.down, 0.20, 0.82),
                k: [kf; 2],
            }),
            Part::Down,
            hidden,
        );
        // Top tube.
        if let Some((secs, below, path)) = &l.top {
            // Its fillet does not climb over the head tube's flat end.
            frame.flat = Some((top, up, l.head[2].r + 0.025));
            let a = f.bb + f.seat_dir * l.cluster;
            let b = top - up * *below;
            let dir = (b - a).normalize();
            let front = Vec3::new(0.0, -dir.z, dir.y);
            let path = beside(a, b, path, front);
            put(
                &mut frame,
                Tube::new(Sweep {
                    path: &path,
                    front,
                    secs: &along(secs, 0.4, 0.6),
                    k: [kf; 2],
                }),
                Part::Top,
                hidden,
            );
        }
        // Bottom bracket shell.
        put(
            &mut frame,
            Tube::bar(
                f.bb - Vec3::X * 0.036,
                f.bb + Vec3::X * 0.036,
                Vec3::Y,
                Sec {
                    a: l.shell,
                    f: l.shell,
                    r: l.shell,
                    nf: 2.0,
                    nr: 2.0,
                    w: 0.0,
                },
                l.fillet[1].max(0.8 * kf),
            ),
            Part::Shell,
            [End::Flat(0.001); 2],
        );
        // The stays, their dropouts and what is mounted on them.
        let mid = 0.5 * (DROPOUT_REAR[0] + DROPOUT_REAR[1]);
        let ks = l.fillet[1];
        let stays_from = f.bb + f.seat_dir * l.stays_at;
        for (i, side) in [-1.0f32, 1.0].into_iter().enumerate() {
            let x = |v: f32| Vec3::X * side * v;
            let drop = |g: f32, k: f32| f.bb.lerp(f.rear_hub, g) - Vec3::Y * l.chain_drop[i] * k;
            let end = |from: Vec3| f.rear_hub + (f.rear_hub - from).normalize() * 0.007;
            let path = [
                f.bb + x(0.62 * l.chain_x),
                drop(0.09, 0.6) + x(0.80 * l.chain_x),
                drop(0.20, 1.0) + x(l.chain_x),
                // (The mountain bike's wide stays pass close to the cranks.)
                drop(0.42, 1.0) + x(0.5 * l.chain_x + if d.suspension { 0.0285 } else { 0.030 }),
                drop(0.70, 0.35) + x(0.0625),
                drop(0.88, 0.0) + x(mid),
                end(f.bb) + x(mid),
            ];
            put(
                &mut frame,
                Tube::new(Sweep {
                    path: &path,
                    front: Vec3::Y,
                    secs: &[
                        (0.0, l.chain[0]),
                        (0.22, l.chain[0].lerp(&l.chain[1], 0.35)),
                        (0.55, l.chain[1]),
                        (0.8, l.chain[1].lerp(&l.chain[2], 0.3)),
                        (0.97, l.chain[2]),
                    ],
                    k: [ks, 0.008],
                }),
                Part::ChainStay,
                [End::Hidden, End::Flat(0.0)],
            );
            let line = f.rear_hub - stays_from;
            let back = Vec3::new(0.0, -line.z, line.y).normalize();
            let back = if back.z < 0.0 { -back } else { back };
            let on = |g: f32, bow: f32| stays_from.lerp(f.rear_hub, g) + back * l.stays_bow * bow;
            // Out of the seat tube's rear – or, where that hugs the wheel,
            // out of its sides, so that the stay is beside the tyre before
            // it comes to it (and not so far in that its nose comes out of
            // the seat tube's narrow front).
            let (start, early) = if l.hug.is_some() {
                (on(-0.02, 0.0) + x(0.08 * l.stays_x), [0.58, 0.92])
            } else {
                (stays_from, [0.25, 0.80])
            };
            let path = [
                start,
                on(0.05, 0.2) + x(early[0] * l.stays_x),
                on(0.13, 0.55) + x(early[1] * l.stays_x),
                on(0.25, 1.0) + x(l.stays_x),
                on(0.44, 1.1) + x(0.5 * l.stays_x + 0.022),
                on(0.68, 0.55) + x(0.0600),
                on(0.88, 0.0) + x(mid),
                end(stays_from) + x(mid),
            ];
            put(
                &mut frame,
                Tube::new(Sweep {
                    path: &path,
                    front: -back,
                    secs: &[
                        (0.0, l.stays[0]),
                        (0.35, l.stays[1]),
                        (0.75, l.stays[1]),
                        (0.97, l.stays[2]),
                    ],
                    k: [ks, 0.008],
                }),
                Part::SeatStay,
                [End::Hidden, End::Flat(0.0)],
            );
            put(
                &mut frame,
                Tube::bar(
                    f.rear_hub + x(DROPOUT_REAR[0]),
                    f.rear_hub + x(DROPOUT_REAR[1]),
                    Vec3::Y,
                    round(12.6),
                    0.009,
                ),
                Part::Dropout,
                [End::Flat(0.001); 2],
            );
        }
        // The bridge between the seat stays over the tyre: the rear brake
        // is bolted to it, the folding bike's mudguard hangs on it. Where
        // the seat tube follows the wheel there is no room for one: that
        // brake stands on the stays.
        if l.hug.is_none() && !d.disc_brakes {
            let [a, b] = [1, 2].map(|back| {
                let stays: Vec<usize> = pieces
                    .iter()
                    .filter(|p| p.part == Part::SeatStay)
                    .map(|p| p.tube)
                    .collect();
                let t = &frame.tubes[stays[2 - back]];
                t.frame(share_at(t, f.rear_hub, radius + BRIDGE)).0
            });
            let tube = frame.add(Tube::bar(a, b, Vec3::Y, round(5.4), 0.009));
            pieces.push(Piece {
                tube,
                part: Part::Bridge,
                ends: hidden,
            });
        }
        frame.clear = Some(Clear {
            hub: f.rear_hub,
            radius,
            half: d.tyre * 0.5 + l.room[1],
        });
        let (fork, fork_pieces) = if d.suspension {
            suspension(l, d, f, bottom)
        } else {
            rigid_fork(l, d, f, bottom)
        };
        Self {
            lines: l,
            frame,
            pieces,
            fork,
            fork_pieces,
            head: [bottom, top],
            seat_top,
            down,
            seat,
        }
    }

    pub fn down_tube(&self) -> &Tube {
        &self.frame.tubes[self.down]
    }

    /// The top tube (the folding bike's main beam).
    pub fn top_tube(&self) -> &Tube {
        let top = self.pieces.iter().find(|p| p.part == Part::Top);
        top.map_or(self.down_tube(), |p| &self.frame.tubes[p.tube])
    }

    pub fn seat_tube(&self) -> &Tube {
        &self.frame.tubes[self.seat]
    }

    /// The left and the right seat stay.
    pub fn seat_stays(&self) -> [&Tube; 2] {
        self.pair(Part::SeatStay)
    }

    /// The left and the right chain stay (from the bracket to the hub).
    pub fn chain_stays(&self) -> [&Tube; 2] {
        self.pair(Part::ChainStay)
    }

    fn pair(&self, part: Part) -> [&Tube; 2] {
        let mut it = self
            .pieces
            .iter()
            .filter(|p| p.part == part)
            .map(|p| &self.frame.tubes[p.tube]);
        [it.next().expect("a stay"), it.next().expect("a stay")]
    }

    /// A rigid fork's blades: one tube from the left fork end over the
    /// crown to the right one.
    pub fn blades(&self) -> &Tube {
        let b = self.fork_pieces.iter().find(|p| p.part == Part::Blades);
        &self.fork.tubes[b.expect("a rigid fork").tube]
    }
}

/// A rigid fork: one arch from dropout to dropout through the crown, the
/// crown's top the head tube's lower end carried on.
fn rigid_fork(l: &FrameLines, d: &Design, f: &Frame, bottom: Vec3) -> (Body, Vec<Piece>) {
    let down = f.steer_dir;
    let fwd = f.rake_dir();
    let mut body = Body::default();
    let top = bottom + down * CROWN_GAP;
    let k = l.fillet[2];
    // Its lower end stays inside the arch, in front and behind too, where a
    // deep head tube is deeper than the arch.
    let foot = {
        let s = l.head[0].lerp(&l.fork[0], 0.35);
        Sec {
            f: s.f.min(l.fork[0].f - 0.004),
            r: s.r.min(l.fork[0].r - 0.004),
            ..s
        }
    };
    let crown = body.add(Tube::new(Sweep {
        path: &[top, top + down * (l.fork[0].a + 0.004)],
        front: fwd,
        secs: &[(0.0, l.head[0]), (1.0, foot)],
        k: [k; 2],
    }));
    let blade = f.fork_blade();
    let length = blade[0].distance(f.front_hub);
    let mid = 0.5 * (DROPOUT_FRONT[0] + DROPOUT_FRONT[1]);
    // The blade's line at `s` from the crown (0) to the axle (1).
    let line = |s: f32| {
        let u = s * (blade.len() - 1) as f32;
        let i = (u as usize).min(blade.len() - 2);
        blade[i].lerp(blade[i + 1], u - i as f32)
    };
    // The arch's middle: under the crown's top by its thickness.
    let apex = top + down * (l.fork[0].a + 0.004);
    let shoulder = |h: f32| (apex - blade[0]).dot(down) / length + h / length;
    let half = [
        (shoulder(0.000), 0.55 * l.fork_x),
        (shoulder(0.006), 0.98 * l.fork_x),
        (shoulder(0.034), 1.13 * l.fork_x),
        (shoulder(0.075), 1.14 * l.fork_x + 0.0006),
        (0.52, 0.30 * l.fork_x + 0.0380),
        (0.70, 0.0535),
        (0.86, mid),
        (1.0 + 0.006 / length, mid),
    ];
    let mut path: Vec<Vec3> = half
        .iter()
        .rev()
        .map(|&(s, x)| line(s) - Vec3::X * x)
        .collect();
    path.push(apex);
    path.extend(half.iter().map(|&(s, x)| line(s) + Vec3::X * x));
    let s = &l.fork;
    // The blade's end stays inside the round one about the axle.
    let tip = Sec {
        f: s[2].f.min(0.0085),
        r: s[2].r.min(0.0085),
        ..s[2]
    };
    let one = [
        (0.0, tip),
        (0.012, tip),
        (0.06, s[2]),
        (0.22, s[1].lerp(&s[2], 0.25)),
        (0.36, s[1]),
        (0.445, s[0].lerp(&s[1], 0.35)),
    ];
    let mut secs = one.to_vec();
    secs.push((0.5, s[0]));
    secs.extend(one.iter().rev().map(|(t, s)| (1.0 - t, *s)));
    let blades = body.add(Tube::new(Sweep {
        path: &path,
        front: fwd,
        secs: &secs,
        k: [k; 2],
    }));
    let mut pieces = vec![
        Piece {
            tube: blades,
            part: Part::Blades,
            ends: [End::Flat(0.0); 2],
        },
        Piece {
            tube: crown,
            part: Part::Crown,
            ends: [End::Flat(0.0012), End::Hidden],
        },
    ];
    for side in [-1.0f32, 1.0] {
        let x = |v: f32| f.front_hub + Vec3::X * side * v;
        let tube = body.add(Tube::bar(
            x(DROPOUT_FRONT[0]),
            x(DROPOUT_FRONT[1]),
            Vec3::Y,
            round(11.5),
            0.010,
        ));
        pieces.push(Piece {
            tube,
            part: Part::Dropout,
            ends: [End::Flat(0.001); 2],
        });
    }
    if d.disc_brakes {
        // The brake's mount behind the left blade.
        let t = &body.tubes[blades];
        let (p0, _, y, s0) = t.frame(0.085);
        let (p1, _, _, s1) = t.frame(0.155);
        let tube = body.add(Tube::bar(
            p0 - y * (s0.r * 0.8),
            p1 - y * (s1.r * 0.8),
            -y,
            oval(6.0, 7.0, 3.0),
            0.007,
        ));
        pieces.push(Piece {
            tube,
            part: Part::Mount,
            ends: [End::Hidden; 2],
        });
    }
    body.clear = Some(Clear {
        hub: f.front_hub,
        radius: d.wheel_radius + l.room[0],
        half: d.tyre * 0.5 + l.room[1],
    });
    (body, pieces)
}

/// How far down the steering axis the suspension fork's lower legs begin.
const LOWERS: f32 = 0.172;

/// The suspension fork: the crown with a lug round each stanchion, and the
/// lower legs with the arch over the tyre. The offset is in the crown: the
/// legs run beside the steering axis, ahead of it by the offset.
fn suspension(l: &FrameLines, d: &Design, f: &Frame, bottom: Vec3) -> (Body, Vec<Piece>) {
    let down = f.steer_dir;
    let fwd = f.rake_dir();
    let rake = fwd * f.fork_offset();
    let mut body = Body::default();
    let mut pieces = Vec::new();
    let mut put = |b: &mut Body, t: Tube, part: Part, ends: [End; 2]| {
        let tube = b.add(t);
        pieces.push(Piece { tube, part, ends });
    };
    let k = l.fillet[2];
    let top = bottom + down * CROWN_GAP;
    put(
        &mut body,
        Tube::bar(top, top + down * 0.030, fwd, l.head[0], k),
        Part::Crown,
        [End::Flat(0.0012), End::Flat(0.002)],
    );
    let at = |x: f32, r: f32, t: f32| top + down * t + rake * r + Vec3::X * x;
    let path = [
        at(-l.fork_x, 1.0, 0.026),
        at(-0.72 * l.fork_x, 0.95, 0.024),
        at(-0.40 * l.fork_x, 0.45, 0.017),
        at(0.0, 0.25, 0.015),
        at(0.40 * l.fork_x, 0.45, 0.017),
        at(0.72 * l.fork_x, 0.95, 0.024),
        at(l.fork_x, 1.0, 0.026),
    ];
    let slim = Sec {
        a: 0.0125,
        f: 0.0185,
        r: 0.0185,
        ..l.fork[0]
    };
    put(
        &mut body,
        Tube::new(Sweep {
            path: &path,
            front: fwd,
            secs: &[(0.0, slim), (0.5, l.fork[0]), (1.0, slim)],
            k: [k; 2],
        }),
        Part::Arch,
        [End::Hidden; 2],
    );
    let foot = f.front_hub;
    for side in [-1.0f32, 1.0] {
        let x = Vec3::X * side * l.fork_x;
        put(
            &mut body,
            Tube::bar(
                f.head_bottom + rake + x + down * 0.004,
                f.head_bottom + rake + x + down * 0.044,
                fwd,
                round(22.5),
                0.016,
            ),
            Part::Lug,
            [End::Flat(0.002); 2],
        );
        let start = f.head_bottom + rake + x + down * LOWERS;
        put(
            &mut body,
            Tube::new(Sweep {
                path: &[start, foot + x + down * 0.016],
                front: fwd,
                secs: &[
                    (0.0, l.fork[1]),
                    (0.2, l.fork[1]),
                    (0.55, l.fork[2]),
                    (0.90, l.fork[2]),
                    (1.0, l.fork[2].lerp(&round(13.0), 0.8)),
                ],
                k: [0.010; 2],
            }),
            Part::Lower,
            [End::Flat(0.0015), End::Flat(0.003)],
        );
        // The axle's boss in the leg's foot.
        put(
            &mut body,
            Tube::bar(
                foot + Vec3::X * side * 0.0515,
                foot + Vec3::X * side * (l.fork_x + 0.016),
                fwd,
                round(14.0),
                0.012,
            ),
            Part::Dropout,
            [End::Flat(0.001); 2],
        );
    }
    // The arch over the tyre, ahead of the legs' middle.
    let base = f.head_bottom + rake;
    let crest = (f.front_hub - f.head_bottom).dot(down) - d.wheel_radius - l.room[0] - 0.012;
    let on = |x: f32, t: f32, n: f32| base + down * t + fwd * n + Vec3::X * x;
    let h = l.fork_x;
    let path = [
        on(-h, LOWERS + 0.040, 0.008),
        on(-h, LOWERS + 0.012, 0.016),
        on(-0.90 * h, crest + 0.020, 0.024),
        on(-0.50 * h, crest, 0.026),
        on(0.0, crest - 0.001, 0.027),
        on(0.50 * h, crest, 0.026),
        on(0.90 * h, crest + 0.020, 0.024),
        on(h, LOWERS + 0.012, 0.016),
        on(h, LOWERS + 0.040, 0.008),
    ];
    put(
        &mut body,
        Tube::new(Sweep {
            path: &path,
            front: fwd,
            secs: &[
                (0.0, oval(8.0, 17.0, 2.8)),
                (0.28, oval(6.0, 19.0, 3.2)),
                (0.5, oval(6.5, 20.0, 3.4)),
                (0.72, oval(6.0, 19.0, 3.2)),
                (1.0, oval(8.0, 17.0, 2.8)),
            ],
            k: [0.012; 2],
        }),
        Part::Brace,
        [End::Hidden; 2],
    );
    if d.disc_brakes {
        let x = -Vec3::X * l.fork_x;
        let p = |t: f32| foot + x - down * t - fwd * 0.016;
        put(
            &mut body,
            Tube::bar(p(0.045), p(0.105), -fwd, oval(7.0, 8.0, 3.0), 0.008),
            Part::Mount,
            [End::Hidden; 2],
        );
    }
    body.clear = Some(Clear {
        hub: f.front_hub,
        radius: d.wheel_radius + l.room[0],
        half: d.tyre * 0.5 + l.room[1],
    });
    (body, pieces)
}

/// The mesh's size per part and level; `None`: left out.
fn size(part: Part, level: Level, off: [f32; 2]) -> Option<Grid> {
    let g = |s: u32, r: u32, j: f32| Some(grid(s, r, j));
    let over = |s: u32, r: u32| {
        Some(Grid {
            overlap: 0.0045,
            meet: false,
            sink: 0.0008,
            ..grid(s, r, 1.0)
        })
    };
    // The coarse levels: rows where the shape needs them, the joints
    // overlapping by more.
    let few = |sides: u32, rows: u32| {
        let (off, overlap) = if level == Level::Group {
            (off[0], 0.006)
        } else {
            (off[1], 0.010)
        };
        Some(Grid {
            sides,
            rows,
            joint: 0.0,
            overlap,
            off,
            meet: false,
            sink: 0.0,
        })
    };
    match level {
        Level::Close => match part {
            Part::Head => g(22, 12, 1.6),
            Part::Down => g(18, 16, 7.0),
            Part::Top => g(14, 16, 7.0),
            Part::Seat => g(16, 17, 5.0),
            Part::Shell => g(18, 6, 2.0),
            Part::ChainStay => g(10, 13, 2.5),
            Part::SeatStay => g(10, 12, 3.0),
            // (Too short to be cut to their joints' lines.)
            Part::Dropout => over(10, 2),
            Part::Mount => over(8, 4),
            Part::Bridge => g(10, 5, 1.5),
            Part::Blades => g(14, 29, 2.0),
            Part::Crown => g(20, 5, 1.0),
            Part::Lug => g(12, 2, 1.0),
            Part::Lower => g(11, 6, 2.0),
            Part::Arch | Part::Brace => g(8, 8, 1.5),
        },
        Level::Group => match part {
            Part::Mount if off[0] < 0.0028 => few(4, 2),
            Part::Mount | Part::Bridge => None,
            Part::ChainStay | Part::SeatStay => few(4, 8),
            Part::Dropout => few(6, 5),
            Part::Lug | Part::Lower => few(8, 8),
            Part::Shell => few(if off[0] < 0.0028 { 8 } else { 6 }, 4),
            Part::Crown => few(6, 4),
            _ => few(6, 14),
        },
        Level::Far => match part {
            Part::Dropout | Part::Mount | Part::Bridge | Part::Brace => None,
            _ => few(4, 8),
        },
    }
}

/// A body's nets as they are kept, and by what: the body's shape, the level
/// and its tolerance.
type Nets = Arc<Vec<(Part, Net)>>;
type NetsOf = (u64, u8, [u32; 2]);

/// The nets of `body`'s pieces at `level`. They are the costly part of a
/// bike and depend on the frame's lines alone, not on its paint or parts:
/// each is made once and kept (some 30 kB a frame and level), so that a
/// field of fitted bikes costs no more than its few frames.
fn nets(body: &Body, pieces: &[Piece], level: Level, off: [f32; 2]) -> Nets {
    let key = (body.key(), level as u8, off.map(f32::to_bits));
    kept(key).unwrap_or_else(|| keep(key, make_nets(body, pieces, level, off)))
}

static KEPT: Mutex<BTreeMap<NetsOf, Nets>> = Mutex::new(BTreeMap::new());

fn kept(key: NetsOf) -> Option<Nets> {
    let list = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    list.get(&key).cloned()
}

fn keep(key: NetsOf, n: Vec<(Part, Net)>) -> Nets {
    let n = Arc::new(n);
    let mut list = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    list.insert(key, n.clone());
    n
}

/// Makes the close nets of frame and fork, a row of a net at a time
/// ([`crate::steps`]), so that [`build`] finds them kept.
pub(super) async fn prepare(shape: &FrameShape) {
    let (level, off) = (Level::Close, shape.lines.off);
    for (body, pieces) in [
        (&shape.frame, &shape.pieces),
        (&shape.fork, &shape.fork_pieces),
    ] {
        let key = (body.key(), level as u8, off.map(f32::to_bits));
        if kept(key).is_some() {
            continue;
        }
        let mut list = Vec::new();
        for (part, tube, g, ends) in nets_wanted(pieces, level, off) {
            list.push((part, Net::new_in_steps(body, tube, g, ends).await));
        }
        keep(key, list);
    }
}

/// The pieces `level` draws: their tube, its mesh's size and its ends.
fn nets_wanted(
    pieces: &[Piece],
    level: Level,
    off: [f32; 2],
) -> Vec<(Part, usize, Grid, [End; 2])> {
    pieces
        .iter()
        .filter_map(|p| {
            let g = size(p.part, level, off)?;
            // Bevels are the close level's; the faces in the seam between
            // the head tube and the crown too.
            let coarse = |e: End| match e {
                End::Flat(_) => End::Flat(0.0),
                End::Hidden => End::Hidden,
            };
            let ends = match (p.part, level) {
                (_, Level::Close) => p.ends,
                (Part::Crown, _) => [End::Hidden; 2],
                (Part::Head, _) => [End::Hidden, End::Flat(0.0)],
                _ => p.ends.map(coarse),
            };
            Some((p.part, p.tube, g, ends))
        })
        .collect()
}

fn make_nets(body: &Body, pieces: &[Piece], level: Level, off: [f32; 2]) -> Vec<(Part, Net)> {
    let todo = nets_wanted(pieces, level, off);
    let make = |&(part, tube, g, ends): &(Part, usize, Grid, [End; 2])| {
        (part, Net::new(body, tube, g, ends))
    };
    // Each on a thread of its own where there are threads: a bike that
    // comes into sight does not hold the picture up.
    #[cfg(not(target_arch = "wasm32"))]
    {
        let make = &make;
        std::thread::scope(|s| {
            let jobs: Vec<_> = todo.iter().map(|t| s.spawn(move || make(t))).collect();
            jobs.into_iter()
                .map(|j| j.join().expect("a net's thread"))
                .collect()
        })
    }
    #[cfg(target_arch = "wasm32")]
    todo.iter().map(make).collect()
}

/// Builds the frame, the fork, the covers and what is fixed to them at
/// `level` into `p`, the paint in `slot`.
pub(super) fn build(
    p: &mut Parts,
    shape: &FrameShape,
    d: &Design,
    kit: &Kit,
    f: &Frame,
    slot: &'static str,
    level: Level,
) {
    let l = shape.lines;
    let close = level == Level::Close;
    for (part, net) in nets(&shape.frame, &shape.pieces, level, l.off).iter() {
        net.emit(p, |_, _| slot, slot);
        if kit.livery && level != Level::Far {
            match part {
                Part::Down => crate::livery::down_tube_text(p, net, shape.down_tube()),
                Part::Head => {
                    crate::livery::unicorn(p, net, shape.head[0], shape.head[1], l.head[1].a)
                }
                _ => {}
            }
        }
    }
    // The fork: painted with the frame; the suspension fork is black.
    let fork_slot = if d.suspension { "component" } else { slot };
    // The arch's side towards the wheel (its section's angle 0) in the
    // livery's pink: the border runs along the blade.
    let inside = |phi: f32, _: Vec3, _: Vec3| {
        if kit.livery && phi.cos() > 0.45 {
            crate::livery::PINK
        } else {
            fork_slot
        }
    };
    for (part, net) in nets(&shape.fork, &shape.fork_pieces, level, l.off).iter() {
        if *part == Part::Blades {
            net.emit_by(p, inside, fork_slot);
        } else {
            net.emit(p, |_, _| fork_slot, fork_slot);
        }
    }
    if d.suspension {
        stanchions(p, l, f, level);
    }
    if !close {
        return;
    }
    // The bearings' covers: over the head tube a cone up to the spacers.
    let [bottom, top] = shape.head;
    let up = -f.steer_dir;
    let sides = 24;
    let cover = if d.folding { "chrome" } else { "component" };
    let mut b = Body::default();
    b.add(Tube::new(Sweep {
        path: &[top - up * 0.004, top + up * COVER],
        front: f.rake_dir(),
        secs: &[
            (0.0, l.head[2].grown(-0.0013)),
            (0.36, l.head[2].grown(-0.0013)),
            (1.0, round(18.6)),
        ],
        k: [0.0; 2],
    }));
    Net::new(&b, 0, grid(sides, 4, 1.0), [End::Hidden, End::Flat(0.0008)]).emit(
        p,
        |_, _| cover,
        cover,
    );
    // The dark seam between the head tube and the crown.
    let mut b = Body::default();
    b.add(Tube::bar(
        bottom + up * 0.002,
        bottom - up * (CROWN_GAP + 0.002),
        f.rake_dir(),
        l.head[0].grown(-0.0022),
        0.0,
    ));
    Net::new(&b, 0, grid(sides, 2, 1.0), [End::Hidden; 2]).emit(p, |_, _| "component", "component");
    details(p, shape, d, kit, f);
    if let Some(r) = l.bead {
        beads(p.slot(slot), shape, r);
    }
}

/// The suspension fork's stanchions and their wipers.
fn stanchions(p: &mut Parts, l: &FrameLines, f: &Frame, level: Level) {
    let down = f.steer_dir;
    let base = f.head_bottom + f.rake_dir() * f.fork_offset();
    let sides = match level {
        Level::Close => 14,
        Level::Group => 8,
        Level::Far => 3,
    };
    for side in [-1.0f32, 1.0] {
        let x = base + Vec3::X * side * l.fork_x;
        p.slot("metal").tube(
            x + down * 0.036,
            x + down * (LOWERS + 0.004),
            0.0162,
            0.0162,
            sides,
            false,
        );
        if level == Level::Close {
            // The wiper on the leg's lip, and the caps on the crown.
            lathe(
                p.slot("component"),
                x + down * LOWERS,
                -down,
                &[(0.0, 0.0206), (0.0040, 0.0206), (0.0075, 0.0163)],
                sides,
            );
            lathe(
                p.slot("metal"),
                x + down * 0.0045,
                -down,
                &[(0.0, 0.0150), (0.0040, 0.0145), (0.0040, 0.0)],
                sides,
            );
        }
    }
}

/// A turned part: `profile` of (height along `axis` from `at`, radius),
/// each step shaded flat round the edges.
pub fn lathe(s: &mut Shape, at: Vec3, axis: Vec3, profile: &[(f32, f32)], sides: u32) {
    let u = axis.any_orthonormal_vector();
    let v = axis.cross(u);
    for w in profile.windows(2) {
        let ((h0, r0), (h1, r1)) = (w[0], w[1]);
        let n2 = glam::Vec2::new(h1 - h0, r0 - r1).normalize_or(glam::Vec2::X);
        let mut verts = Vec::with_capacity(2 * sides as usize);
        for k in 0..sides {
            let a = k as f32 / sides as f32 * TAU;
            let e = u * a.cos() + v * a.sin();
            let n = e * n2.x + axis * n2.y;
            verts.push((at + axis * h0 + e * r0, n));
            verts.push((at + axis * h1 + e * r1, n));
        }
        let mut tris = Vec::new();
        for k in 0..sides {
            let j = (k + 1) % sides;
            let (a, b, c, d) = (2 * k, 2 * j, 2 * k + 1, 2 * j + 1);
            if r0 > 0.0 {
                tris.push([a, b, c]);
            }
            if r1 > 0.0 {
                tris.push([b, d, c]);
            }
        }
        s.add_shaded(&verts, &tris);
    }
}

/// A round-headed bolt standing `h` out of a surface at `at`.
pub fn bolt(s: &mut Shape, at: Vec3, out: Vec3, r: f32, h: f32) {
    let first = s.positions.len();
    lathe(
        s,
        at - out * 0.001,
        out,
        &[
            (0.0, r),
            (0.45 * h + 0.001, r),
            (h + 0.001, 0.62 * r),
            (h + 0.001, 0.0),
        ],
        8,
    );
    s.finish_from(first, Finish::Bolt, |_| 0.0);
}

/// The close level's small parts: axle ends, the seat clamp, the bottle
/// bosses, the folding bike's hinge.
fn details(p: &mut Parts, shape: &FrameShape, d: &Design, kit: &Kit, f: &Frame) {
    let l = shape.lines;
    // The axles' ends in the dropouts, a hollow for the key.
    let green = kit.green && kit.rim_livery;
    let axle = if green {
        crate::livery::ANODISED
    } else {
        "metal"
    };
    let front = if d.suspension {
        l.fork_x + 0.016
    } else {
        DROPOUT_FRONT[1]
    };
    for (hub, x) in [(f.front_hub, front), (f.rear_hub, DROPOUT_REAR[1])] {
        for side in [-1.0f32, 1.0] {
            let v = [
                corner(side * (x - 0.001), 0.0085),
                corner(side * (x + 0.0022), 0.0080),
                corner(side * (x + 0.0022), 0.0038),
                corner(side * (x - 0.0010), 0.0038),
                corner(side * (x - 0.0010), 0.0),
            ];
            turn_solid(p.slot(axle), hub, &v, 10);
        }
        // The axle between the hub's end and the rear dropouts.
        if x > 0.07 && hub == f.rear_hub {
            for side in [-1.0f32, 1.0] {
                p.slot(axle).tube(
                    hub + Vec3::X * side * 0.0655,
                    hub + Vec3::X * side * (DROPOUT_REAR[0] + 0.0005),
                    0.0065,
                    0.0065,
                    12,
                    false,
                );
            }
        }
    }
    // The seat tube's clamp with its bolt behind, or the cover of a clamp
    // inside the frame.
    let up = f.seat_dir;
    let front = Vec3::new(0.0, up.z, -up.y);
    let top = shape.seat_top;
    let r = l.seat[2].a;
    if l.collar {
        let slot = if d.folding { "chrome" } else { "component" };
        lathe(
            p.slot(slot),
            top - up * 0.0125,
            up,
            &[
                (0.0, r + 0.0002),
                (0.0, r + 0.0030),
                (0.0008, r + 0.0036),
                (0.0132, r + 0.0036),
                (0.0140, r + 0.0030),
                (0.0140, l.post.a - 0.0004),
            ],
            18,
        );
        let back = top - up * 0.0055 - front * (r + 0.0065);
        let turn_to = Quat::from_mat3(&glam::Mat3::from_cols(Vec3::X, up, Vec3::X.cross(up)));
        for side in [-1.0f32, 1.0] {
            p.slot(slot).cuboid(
                back + Vec3::X * side * 0.0040,
                Vec3::new(0.0030, 0.0055, 0.0055),
                turn_to,
            );
        }
        let bolt_slot = "metal";
        for side in [-1.0f32, 1.0] {
            bolt(
                p.slot(bolt_slot),
                back + Vec3::X * side * 0.0070 - front * 0.0010,
                Vec3::X * side,
                0.0032,
                0.0022,
            );
        }
    }
    // Bosses for cages and bags where nothing is fitted.
    let boss = |p: &mut Parts, t: &Tube, s: f32, front: bool| {
        let phi = if front { 0.5 * PI } else { -0.5 * PI };
        let (_, _, y, _) = t.frame(s);
        let n = if front { y } else { -y };
        bolt(p.slot("metal"), t.point(s, phi), n, 0.0042, 0.0016);
    };
    if d.bottles < 2 && !d.folding {
        let t = shape.seat_tube();
        for h in [0.130, 0.194] {
            boss(p, t, h / t.length, true);
        }
    }
    if d.bottles < 1 && !d.folding {
        let t = shape.down_tube();
        for h in [0.200, 0.264] {
            boss(p, t, h / t.length, false);
        }
    }
    if d.knobs > 0.0 && !d.suspension && !d.folding {
        // Gravel: a third cage under the down tube, three bosses on each
        // blade.
        let t = shape.down_tube();
        for h in [0.170, 0.234] {
            boss(p, t, h / t.length, true);
        }
        let t = &shape.fork.tubes[1];
        for s in [0.19, 0.245, 0.30] {
            for (s, phi) in [(s, PI), (1.0 - s, 0.0)] {
                let at = t.point(s, phi);
                let (c, ..) = t.frame(s);
                let n = (at - c).normalize();
                let out = Vec3::X * at.x.signum();
                let (at, n) = if n.dot(out) > 0.0 {
                    (at, n)
                } else {
                    (t.point(s, PI - phi), -n)
                };
                bolt(p.slot("metal"), at, n, 0.0038, 0.0014);
            }
        }
    }
}

/// The weld beads: a round seam where a tube of a metal frame meets the
/// ones before it.
fn beads(s: &mut Shape, shape: &FrameShape, r: f32) {
    let body = &shape.frame;
    const ROUND: usize = 12;
    const FINE: usize = 160;
    for piece in &shape.pieces {
        if !matches!(
            piece.part,
            Part::Seat | Part::Down | Part::Top | Part::ChainStay | Part::SeatStay
        ) {
            continue;
        }
        let t = &body.tubes[piece.tube];
        let r = if matches!(piece.part, Part::ChainStay | Part::SeatStay) {
            0.75 * r
        } else {
            r
        };
        for end in 0..2 {
            if piece.ends[end] != End::Hidden {
                continue;
            }
            // Which neighbour the end is in: the one its line ends deepest.
            let tip = t.frame(end as f32).0;
            let Some(other) = shape
                .pieces
                .iter()
                .filter(|q| {
                    q.tube != piece.tube && matches!(q.part, Part::Head | Part::Seat | Part::Shell)
                })
                .map(|q| q.tube)
                .min_by(|&a, &b| {
                    body.tubes[a]
                        .distance(tip)
                        .0
                        .total_cmp(&body.tubes[b].distance(tip).0)
                })
            else {
                continue;
            };
            let other = &body.tubes[other];
            let at = |j: usize| {
                let u = j as f32 / FINE as f32;
                if end == 0 { u } else { 1.0 - u }
            };
            let mut ring: Vec<(Vec3, Vec3)> = Vec::new();
            for k in 0..ROUND {
                let phi = k as f32 / ROUND as f32 * TAU;
                let d = |s: f32| other.distance(t.point(s, phi)).0;
                // From the end outwards: the first place outside.
                let Some(j) = (1..FINE / 2).find(|&j| d(at(j)) > 0.0) else {
                    continue;
                };
                let (mut a, mut b) = (at(j - 1), at(j));
                for _ in 0..12 {
                    let m = 0.5 * (a + b);
                    if d(m) > 0.0 { b = m } else { a = m }
                }
                let q = t.point(0.5 * (a + b), phi);
                ring.push((q, body.normal(q)));
            }
            if ring.len() < ROUND {
                continue;
            }
            const ACROSS: usize = 3;
            let n = ring.len();
            let mut verts = Vec::new();
            for i in 0..n {
                let (q, m) = ring[i];
                let along = (ring[(i + 1) % n].0 - ring[(i + n - 1) % n].0).normalize_or(Vec3::X);
                let m = (m - along * m.dot(along)).normalize_or(m);
                let b = along.cross(m);
                for j in 0..ACROSS {
                    let a = (j as f32 / (ACROSS - 1) as f32 - 0.5) * 1.15 * PI;
                    let e = m * a.cos() + b * a.sin();
                    verts.push((q - m * 0.25 * r + e * r, e));
                }
            }
            let mut tris = Vec::new();
            for i in 0..n as u32 {
                let w = ACROSS as u32;
                let (a, b) = (i * w, (i + 1) % n as u32 * w);
                for j in 0..w - 1 {
                    tris.push([a + j, a + j + 1, b + j]);
                    tris.push([a + j + 1, b + j + 1, b + j]);
                }
            }
            s.add_shaded(&verts, &tris);
        }
    }
}

/// The folding bike's main hinge: two plates round the beam, their pin
/// upright on the left side and a clamp with its lever on the drive side.
pub(super) fn hinge(p: &mut Parts, shape: &FrameShape, slot: &'static str, level: Level) {
    let t = shape.down_tube();
    let (c, dir, front, s) = t.frame(0.5);
    let close = level == Level::Close;
    let sides = if close { 24 } else { 8 };
    for (a, b) in [(-0.0125, -0.0008), (0.0008, 0.0125)] {
        let mut body = Body::default();
        body.add(Tube::bar(
            c + dir * a,
            c + dir * b,
            front,
            s.grown(0.0048),
            0.0,
        ));
        let bevel = if close { 0.0015 } else { 0.0 };
        Net::new(&body, 0, grid(sides, 2, 1.0), [End::Flat(bevel); 2]).emit(p, |_, _| slot, slot);
        if !close {
            break;
        }
    }
    if level == Level::Far {
        return;
    }
    let turned = Quat::from_mat3(&glam::Mat3::from_cols(
        Vec3::X,
        -front,
        Vec3::X.cross(-front),
    ));
    let side = |x: f32, u: f32, along: f32| c + Vec3::X * x - front * u + dir * along;
    if !close {
        p.slot("chrome").cuboid(
            side(s.a + 0.012, 0.004, 0.030),
            Vec3::new(0.004, 0.008, 0.042),
            turned,
        );
        p.slot("metal").tube(
            side(-s.a - 0.0062, 0.62 * s.r, 0.0),
            side(-s.a - 0.0062, -0.62 * s.f, 0.0),
            0.0058,
            0.0058,
            5,
            true,
        );
        return;
    }
    // The hinge's pin upright on the beam's left side, the clamp block, the
    // lever that lies along the beam.
    p.slot("metal").tube(
        side(-s.a - 0.0062, 0.62 * s.r, 0.0),
        side(-s.a - 0.0062, -0.62 * s.f, 0.0),
        0.0058,
        0.0058,
        14,
        true,
    );
    p.slot("chrome").tube(
        side(s.a - 0.004, 0.006, -0.020),
        side(s.a + 0.012, 0.006, -0.020),
        0.0070,
        0.0070,
        14,
        true,
    );
    let mut lever = Body::default();
    lever.add(Tube::new(Sweep {
        path: &[
            side(s.a + 0.0095, 0.006, -0.026),
            side(s.a + 0.0135, 0.006, 0.010),
            side(s.a + 0.0125, 0.004, 0.045),
            side(s.a + 0.0070, 0.001, 0.084),
        ],
        front: -front,
        secs: &[
            (0.0, oval(4.2, 8.5, 2.6)),
            (0.5, oval(3.0, 7.0, 2.6)),
            (1.0, oval(2.6, 9.0, 2.6)),
        ],
        k: [0.0; 2],
    }));
    Net::new(&lever, 0, grid(10, 10, 1.0), [End::Flat(0.001); 2]).emit(
        p,
        |_, _| "chrome",
        "chrome",
    );
}

/// The bar of the seat post up to `high` above the bottom bracket. It is
/// long enough to stay in the seat tube when the saddle moves
/// ±[`crate::pose::MAX_SADDLE_OFFSET_M`] along it. The group level's seat
/// tube has few sides, whose faces lie inside the round one: the post is a
/// little thinner there, so that it does not come out at its sides.
fn post_bar(shape: &FrameShape, f: &Frame, high: f32, level: Level) -> Tube {
    let l = shape.lines;
    let up = f.seat_dir;
    let below = match level {
        Level::Far => 0.05,
        _ => 0.2,
    };
    let sec = match level {
        Level::Group => l.post.grown(-0.0013),
        _ => l.post,
    };
    Tube::bar(
        f.bb + up * (l.cluster - below),
        f.bb + up * high,
        Vec3::new(0.0, up.z, -up.y),
        sec,
        0.0,
    )
}

/// The seat post at `level` in `slot`: in the seat tube's line from `below`
/// under the top tube's height up to the saddle, and on it the clamp's head,
/// set back to the saddle's rails at `top`.
pub(super) fn seat_post(
    p: &mut Parts,
    shape: &FrameShape,
    f: &Frame,
    top: Vec3,
    slot: &'static str,
    level: Level,
) {
    let up = f.seat_dir;
    // (In the saddle's node black parts are its cover by themselves.)
    p.pen(if slot == "component" {
        Finish::Black
    } else {
        Finish::Own
    });
    let front = Vec3::new(0.0, up.z, -up.y);
    let high = (top - f.bb).dot(up);
    let at = |h: f32| f.bb + up * h;
    let mut post = Body::default();
    let short = if level == Level::Close { 0.010 } else { 0.0 };
    post.add(post_bar(shape, f, high - short, level));
    let (sides, bevel) = match level {
        Level::Close => (18, 0.0025),
        Level::Group => (6, 0.0),
        Level::Far => (3, 0.0),
    };
    let ends = [End::Hidden, End::Flat(bevel)];
    Net::new(&post, 0, grid(sides, 2, 1.0), ends).emit(p, |_, _| slot, slot);
    if level != Level::Close {
        p.pen(Finish::Own);
        return;
    }
    // The head: from the post's top back to the rails.
    let mut head = Body::default();
    head.add(Tube::new(Sweep {
        path: &[at(high - 0.034) + front * 0.002, at(high - 0.014), top],
        front,
        secs: &[
            (0.0, oval(8.5, 8.0, 2.4)),
            (0.6, oval(9.0, 10.0, 2.4)),
            (1.0, oval(11.0, 13.0, 2.8)),
        ],
        k: [0.0; 2],
    }));
    Net::new(&head, 0, grid(12, 5, 1.0), [End::Hidden; 2]).emit(p, |_, _| slot, slot);
    p.pen(Finish::Own);
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use super::build;
    use super::*;
    use crate::stable::Stable;

    /// The eight bikes: their name, build and shapes.
    fn eight() -> Vec<(String, Design, Kit, Frame, FrameShape)> {
        let r = rider::build(rider::Detail::High);
        let rider = RiderRig::from_model(&r).unwrap();
        let mut list: Vec<(String, ProfileId, Vec<&str>)> = ProfileId::ALL
            .into_iter()
            .map(|p| (format!("{p:?}"), p, vec![]))
            .collect();
        list.push((
            "newkit".into(),
            ProfileId::RoadAero,
            vec![crate::livery::FRAME_VARIANT],
        ));
        list.into_iter()
            .map(|(name, p, v)| {
                let (d, kit) = configure(p, &v);
                let f = Frame::new(&design(p), &rider);
                let shape = FrameShape::new(lines(p, kit.newkit_frame), &d, &f);
                (name, d, kit, f, shape)
            })
            .collect()
    }

    /// The nets of frame and fork at `level`, without the small mounts.
    fn all_nets(s: &FrameShape, level: Level) -> Vec<(Part, Net, bool)> {
        let frame = nets(&s.frame, &s.pieces, level, s.lines.off);
        let fork = nets(&s.fork, &s.fork_pieces, level, s.lines.off);
        frame
            .iter()
            .map(|(p, n)| (*p, n.clone(), true))
            .chain(fork.iter().map(|(p, n)| (*p, n.clone(), false)))
            .collect()
    }

    type Tri = ([Vec3; 3], [Vec3; 3]);

    fn tris_of(list: &[(Part, Net, bool)]) -> Vec<Tri> {
        let mut p = Parts::new();
        for (_, n, _) in list {
            n.emit(&mut p, |_, _| "frame", "frame");
        }
        tris(p.slot("frame"))
    }

    fn tris(s: &Shape) -> Vec<Tri> {
        s.indices
            .chunks(3)
            .map(|t| {
                (
                    [0, 1, 2].map(|k| s.positions[t[k] as usize]),
                    [0, 1, 2].map(|k| s.normals[t[k] as usize]),
                )
            })
            .collect()
    }

    /// Frame and fork close by stay within their budget (15T).
    #[test]
    fn frames_keep_their_triangles() {
        let mut heavy = false;
        for (name, d, kit, f, shape) in eight() {
            let mut count = [0usize; 3];
            for (k, level) in [Level::Close, Level::Group, Level::Far]
                .into_iter()
                .enumerate()
            {
                let mut p = Parts::new();
                build(
                    &mut p,
                    &shape,
                    &d,
                    &Kit {
                        livery: false,
                        ..kit
                    },
                    &f,
                    "frame",
                    level,
                );
                count[k] = p.triangles();
            }
            println!("{name}: frame and fork {count:?} triangles");
            heavy |= count[0] > 7_000;
        }
        assert!(!heavy);
    }

    /// Every drawn point of the frame lies on the one blended surface of
    /// its tubes, so two tubes' meshes meet in the same fillet (no butted
    /// joint), and is shaded as the surface lies: hardly any face is more
    /// than 25° off its normals.
    #[test]
    fn joints_are_one_surface_and_shaded_like_it() {
        for (name, _, _, _, s) in eight() {
            for level in [Level::Close, Level::Group] {
                let list = all_nets(&s, level);
                let mut off = 0.0f32;
                for (part, n, frame) in &list {
                    let body = if *frame { &s.frame } else { &s.fork };
                    for (i, p) in n.pos.iter().enumerate() {
                        // The bevelled ends' last ring is the end's face.
                        let row = i / n.sides;
                        if !n.out[i] || row == 0 || row + 1 == n.rows {
                            continue;
                        }
                        let e = body.distance(*p);
                        // (These two dive under their neighbour's faces.)
                        let dives = level == Level::Close
                            && e < 0.0
                            && matches!(part, Part::Mount | Part::Dropout);
                        if dives {
                            assert!(e > -9e-4, "{name} {part:?}: {e} deep at {p}");
                            continue;
                        }
                        off = off.max(e.abs());
                        assert!(e.abs() < 3e-4, "{name} {level:?} {part:?}: {e} off at {p}");
                    }
                }
                // Away from the joints every face, over all of it nearly all.
                let (mut all, mut turned) = (0.0f32, 0.0f32);
                for (part, n, frame) in &list {
                    let body = if *frame { &s.frame } else { &s.fork };
                    let near = |p: Vec3| {
                        let mut d: Vec<f32> = body.tubes.iter().map(|t| t.distance(p).0).collect();
                        d.sort_by(f32::total_cmp);
                        // (The seat tube's top edge has its bevel.)
                        let (top, up, ..) = s.seat_tube().frame(1.0);
                        d[1] < 0.03
                            || (p - top).dot(up).abs() < 0.003
                            || body.clear.is_some_and(|c| c.distance(p) < 0.006)
                    };
                    let one = [(*part, n.clone(), true)];
                    for (p, n) in tris_of(&one) {
                        let c = (p[1] - p[0]).cross(p[2] - p[0]);
                        let m = (n[0] + n[1] + n[2]).normalize_or_zero();
                        all += c.length();
                        if c.normalize_or_zero().dot(m) < 25.0f32.to_radians().cos() {
                            turned += c.length();
                            let main = matches!(
                                part,
                                Part::Down | Part::Top | Part::Seat | Part::SeatStay
                            );
                            assert!(
                                level != Level::Close || !main || p.iter().any(|p| near(*p)),
                                "{name} {part:?}: a face at {} off its normals",
                                p[0]
                            );
                        }
                    }
                }
                println!(
                    "{name} {level:?}: off {:.3} mm, {:.2} % of the area over 25 degrees",
                    off * 1e3,
                    100.0 * turned / all
                );
                // The coarse levels carry the fine surface's normals.
                assert!(
                    level != Level::Close || turned / all < 0.07,
                    "{name} {level:?}: {}",
                    turned / all
                );
            }
        }
    }

    /// Regression (the critic's pictures of BK2): the "newk it" fork's pink
    /// inside ended in a torn edge above the calliper. The border between
    /// the pink and the black runs down the blades in one smooth line.
    #[test]
    fn the_forks_two_paints_meet_in_a_smooth_line() {
        let (_, d, kit, f, shape) = eight().pop().unwrap();
        assert!(kit.livery);
        let mut p = Parts::new();
        build(&mut p, &shape, &d, &kit, &f, "frame", Level::Close);
        let list = tris(p.slot(crate::livery::PINK));
        let key = |v: Vec3| (v * 1e5).round().to_array().map(|v| v as i32);
        let mut edges: BTreeMap<_, (i32, Vec3, Vec3)> = BTreeMap::new();
        for (t, _) in &list {
            for k in 0..3 {
                let (a, b) = (t[k], t[(k + 1) % 3]);
                let (ka, kb) = (key(a), key(b));
                let e = edges.entry((ka.min(kb), ka.max(kb))).or_insert((0, a, b));
                e.0 += 1;
            }
        }
        // The border's edges on the fork's front and rear sides, above the
        // calliper and below the crown's arch.
        let border: Vec<(Vec3, Vec3)> = edges
            .values()
            .filter(|e| e.0 == 1)
            .map(|e| (e.1, e.2))
            .filter(|(a, b)| {
                let v = 0.5 * (*a + *b) - f.front_hub;
                let h = v.dot(-f.steer_dir);
                // (The livery's own pink decals are elsewhere.)
                let beside = (v + f.steer_dir * h).with_x(0.0).length();
                (0.02..0.30).contains(&h) && beside < 0.06 && a.x.abs() > 0.02
            })
            .collect();
        assert!(border.len() > 20, "{} edges", border.len());
        for (a, b) in border {
            let e = b - a;
            if e.length() < 0.002 {
                continue;
            }
            let along = e.normalize().dot(f.steer_dir).abs();
            assert!(along > 0.8, "the border turns off at {a}: {along}");
        }
    }

    /// Regression (the review of the bikes): the fork's black brake mount
    /// lay up to 0.12 mm over the pink inside of its blade, whose flat
    /// faces are a little under the round surface: jagged black patches in
    /// the pink. Nothing black lies on the pink beyond the mount's own edge.
    #[test]
    fn no_other_paint_shows_through_the_forks_pink() {
        let (_, d, kit, f, shape) = eight().pop().unwrap();
        let mut p = Parts::new();
        build(&mut p, &shape, &d, &kit, &f, "frame", Level::Close);
        let fork = |t: &Tri| {
            let v = (t.0[0] + t.0[1] + t.0[2]) / 3.0 - f.front_hub;
            let h = v.dot(-f.steer_dir);
            (-0.03..0.34).contains(&h) && (v + f.steer_dir * h).with_x(0.0).length() < 0.05
        };
        let pink: Vec<Tri> = tris(p.slot(crate::livery::PINK))
            .into_iter()
            .filter(fork)
            .collect();
        let black: Vec<Tri> = tris(p.slot("frame")).into_iter().filter(fork).collect();
        assert!(pink.len() > 100 && black.len() > 100);
        // The fork's other pieces: the mount, the crown, the dropouts.
        let others: Vec<&Tube> = shape
            .fork_pieces
            .iter()
            .filter(|p| p.part != Part::Blades)
            .map(|p| &shape.fork.tubes[p.tube])
            .collect();
        assert!(others.len() >= 4);
        let (mut covered, mut near, mut deepest) = (0.0f32, 0.0f32, 0.0f32);
        let mut at = Vec3::ZERO;
        for (t, _) in &pink {
            let cross = (t[1] - t[0]).cross(t[2] - t[0]);
            let n = cross.normalize_or_zero();
            const N: usize = 7;
            let share = 0.5 * cross.length() / (N * (N + 1) / 2) as f32;
            for i in 0..N {
                for j in 0..N - i {
                    let (u, v) = ((i as f32 + 0.33) / N as f32, (j as f32 + 0.33) / N as f32);
                    let q = t[0] + (t[1] - t[0]) * u + (t[2] - t[0]) * v;
                    let over = black
                        .iter()
                        .filter(|b| b.0.iter().any(|c| c.distance(q) < 0.04))
                        .filter_map(|(b, _)| hit(q, n, b))
                        .filter(|h| (2e-6..0.0015).contains(h))
                        .fold(0.0, f32::max);
                    if over == 0.0 {
                        continue;
                    }
                    let edge = others
                        .iter()
                        .map(|t| t.distance(q).0)
                        .fold(f32::MAX, f32::min)
                        - shape.blades().distance(q).0;
                    if edge > 0.0012 {
                        covered += share;
                        if over > deepest {
                            (deepest, at) = (over, q - f.front_hub);
                        }
                    } else {
                        near += share;
                    }
                }
            }
        }
        println!(
            "black over pink: {:.2} mm2 (to {:.3} mm, {at}), {:.2} mm2 at the pieces' edges",
            covered * 1e6,
            deepest * 1e3,
            near * 1e6
        );
        assert!(covered * 1e6 < 0.5, "{} mm2", covered * 1e6);
    }

    /// Seen from outside, a frame shows its outsides: no hole in a joint
    /// or an end through which a tube's inside is seen.
    #[test]
    fn frames_are_closed() {
        let mut open = false;
        for (name, d, kit, f, shape) in eight() {
            for level in [Level::Close, Level::Group] {
                let mut parts = Parts::new();
                build(
                    &mut parts,
                    &shape,
                    &d,
                    &Kit {
                        livery: false,
                        ..kit
                    },
                    &f,
                    "frame",
                    level,
                );
                let list = tris(parts.slot("frame"));
                let (mut seen, mut inside) = (0usize, 0usize);
                let mut at = Vec::new();
                for (yaw, pitch) in (0..12)
                    .map(|k| (k as f32 * 30.0 + 7.0, 0.0f32))
                    .chain((0..6).map(|k| (k as f32 * 60.0 + 20.0, 35.0)))
                    .chain((0..6).map(|k| (k as f32 * 60.0 + 40.0, -35.0)))
                {
                    let (y, q) = (yaw.to_radians(), pitch.to_radians());
                    let look = -Vec3::new(y.sin() * q.cos(), q.sin(), y.cos() * q.cos());
                    let right = look.cross(Vec3::Y).normalize();
                    let up = right.cross(look);
                    const CELL: f32 = 0.0015;
                    const N: usize = 1000;
                    let mut depth = vec![(f32::MAX, false); N * N];
                    for (p, _) in &list {
                        let v = p.map(|v| {
                            let v = v - f.bb - Vec3::new(0.0, 0.25, 0.0);
                            Vec3::new(
                                v.dot(right) / CELL + 0.5 * N as f32,
                                v.dot(up) / CELL + 0.5 * N as f32,
                                v.dot(look),
                            )
                        });
                        let area = (v[1] - v[0]).truncate().perp_dot((v[2] - v[0]).truncate());
                        if area.abs() < 1e-6 {
                            continue;
                        }
                        let lo = v[0].min(v[1]).min(v[2]).floor().max(Vec3::splat(-1e6));
                        let hi = v[0].max(v[1]).max(v[2]);
                        for j in lo.y.max(0.0) as usize..(hi.y.max(0.0) as usize + 1).min(N) {
                            for i in lo.x.max(0.0) as usize..(hi.x.max(0.0) as usize + 1).min(N) {
                                let q = glam::Vec2::new(i as f32 + 0.5, j as f32 + 0.5);
                                let e = |a: Vec3, b: Vec3| {
                                    (b - a).truncate().perp_dot(q - a.truncate()) / area
                                };
                                let w = [e(v[1], v[2]), e(v[2], v[0]), e(v[0], v[1])];
                                if w.iter().any(|w| *w < 0.0) {
                                    continue;
                                }
                                let z = w[0] * v[0].z + w[1] * v[1].z + w[2] * v[2].z;
                                let c = &mut depth[j * N + i];
                                if z < c.0 {
                                    *c = (z, area < 0.0);
                                }
                            }
                        }
                    }
                    for (k, (z, back)) in depth.iter().enumerate() {
                        if *z < f32::MAX {
                            seen += 1;
                            if *back {
                                inside += 1;
                                let u = ((k % N) as f32 - 0.5 * N as f32) * CELL;
                                let v = ((k / N) as f32 - 0.5 * N as f32) * CELL;
                                at.push(right * u + up * v + look * *z + Vec3::new(0.0, 0.25, 0.0));
                            }
                        }
                    }
                }
                let share = inside as f32 / seen as f32;
                println!(
                    "{name} {level:?}: {inside} of {seen} cells show an inside, near the bracket + {:?}",
                    at.iter().step_by(1 + at.len() / 4).collect::<Vec<_>>()
                );
                let most = if level == Level::Close { 3e-4 } else { 2.5e-3 };
                open |= share > most;
            }
        }
        assert!(!open);
    }

    /// The outline (from the side and from the front) of the group level is
    /// the close level's within 4 mm, the far level's the group's within
    /// 16 mm: a change of level does not show.
    #[test]
    fn levels_keep_the_outline() {
        const CELL: f32 = 0.001;
        const W: usize = 1100;
        const H: usize = 900;
        let mask = |list: &[Tri], at: Vec3, side: bool| -> Vec<bool> {
            let mut m = vec![false; W * H];
            for (p, _) in list {
                let v = p.map(|v| {
                    let v = v - at;
                    glam::Vec2::new(
                        (if side { v.z } else { v.x }) / CELL + 0.5 * W as f32,
                        v.y / CELL + 350.0,
                    )
                });
                let area = (v[1] - v[0]).perp_dot(v[2] - v[0]);
                if area.abs() < 1e-6 {
                    continue;
                }
                let lo = v[0].min(v[1]).min(v[2]).max(glam::Vec2::ZERO);
                let hi = v[0].max(v[1]).max(v[2]);
                for j in lo.y as usize..(hi.y as usize + 1).min(H) {
                    for i in lo.x as usize..(hi.x as usize + 1).min(W) {
                        let q = glam::Vec2::new(i as f32 + 0.5, j as f32 + 0.5);
                        let e = |a: glam::Vec2, b: glam::Vec2| (b - a).perp_dot(q - a) / area;
                        if e(v[0], v[1]) >= 0.0 && e(v[1], v[2]) >= 0.0 && e(v[2], v[0]) >= 0.0 {
                            m[j * W + i] = true;
                        }
                    }
                }
            }
            m
        };
        // How far the cells of `a` are from `b` at most (m).
        let beyond = |a: &[bool], b: &[bool]| -> (f32, [f32; 2]) {
            let mut worst = (0i32, [0.0; 2]);
            for (k, set) in a.iter().enumerate() {
                if !*set || b[k] {
                    continue;
                }
                let (x, y) = ((k % W) as i32, (k / W) as i32);
                let mut best = i32::MAX;
                let mut r = 1;
                while r * r < best && r < 60 {
                    for t in -r..=r {
                        for (dx, dy) in [(t, -r), (t, r), (-r, t), (r, t)] {
                            let (u, v) = (x + dx, y + dy);
                            if u >= 0
                                && v >= 0
                                && (u as usize) < W
                                && (v as usize) < H
                                && b[v as usize * W + u as usize]
                            {
                                best = best.min(dx * dx + dy * dy);
                            }
                        }
                    }
                    r += 1;
                }
                if best > worst.0 {
                    let at = |i: i32, o: f32| (i as f32 - o) * CELL;
                    worst = (best, [at(x, 0.5 * W as f32), at(y, 350.0)]);
                }
            }
            ((worst.0 as f32).sqrt() * CELL, worst.1)
        };
        let mut wrong = Vec::new();
        for (name, d, _, f, s) in eight() {
            let of = |level, mounts: bool| -> Vec<Tri> {
                let list: Vec<_> = all_nets(&s, level)
                    .into_iter()
                    // (The stays' bridge is before the wheel.)
                    .filter(|(p, ..)| *p != Part::Bridge && (mounts || *p != Part::Mount))
                    .collect();
                let mut all = tris_of(&list);
                if d.suspension {
                    let mut p = Parts::new();
                    stanchions(&mut p, s.lines, &f, level);
                    all.extend(tris(p.slot("metal")));
                }
                all
            };
            // (The brake mounts are left out against a level that has none.)
            let mounts = size(Part::Mount, Level::Group, s.lines.off).is_some();
            let levels = [
                of(Level::Close, mounts),
                of(Level::Group, mounts),
                of(Level::Group, false),
                of(Level::Far, false),
            ];
            for side in [true, false] {
                let m = [0, 1, 2, 3].map(|k| mask(&levels[k], f.bb, side));
                let d = |a: usize, b: usize| {
                    let (x, y) = (beyond(&m[a], &m[b]), beyond(&m[b], &m[a]));
                    if x.0 > y.0 { x } else { y }
                };
                let (near, far) = (d(0, 1), d(2, 3));
                println!(
                    "{name} {}: group {:.1} mm at {:.3?}, far {:.1} mm at {:.3?}",
                    if side { "side" } else { "front" },
                    near.0 * 1e3,
                    near.1,
                    far.0 * 1e3,
                    far.1
                );
                // 4 and 16 mm, to the cells' diagonal. (The time-trial
                // bike's deep tubes meet in so acute a corner over the
                // bracket that the group level leaves 6 mm of its bottom
                // open.)
                let corner = name == "TimeTrial" && near.1[1] < 0.11;
                let limit = if corner { 0.0062 } else { 0.0043 };
                if near.0 > limit || far.0 > 0.0162 {
                    wrong.push((name.clone(), side, near, far));
                }
            }
        }
        assert!(wrong.is_empty(), "{wrong:?}");
    }

    /// The wheels run free in the frame and the fork, the cranks turn past
    /// the stays, and the chain rings beside the chain stay.
    #[test]
    fn wheels_and_cranks_run_free() {
        let (r, low) = (
            rider::build(rider::Detail::High),
            rider::build(rider::Detail::Low),
        );
        for (name, d, _, f, s) in eight() {
            let v: &[&str] = if name == "newkit" {
                &[crate::livery::FRAME_VARIANT]
            } else {
                &[]
            };
            let p = ProfileId::ALL
                .into_iter()
                .find(|p| format!("{p:?}") == name)
                .unwrap_or(ProfileId::RoadAero);
            let mut tyre = f32::MAX;
            for (_, n, frame) in all_nets(&s, Level::Close) {
                let c = Clear {
                    hub: if frame { f.rear_hub } else { f.front_hub },
                    radius: d.wheel_radius,
                    half: 0.5 * d.tyre,
                };
                for (i, p) in n.pos.iter().enumerate() {
                    if n.out[i] {
                        tyre = tyre.min(c.distance(*p));
                    }
                }
            }
            assert!(tyre > 0.0035, "{name}: {tyre} m to the tyre");
            let m = build_file(p, &r, &low, v);
            let node = m.node(CRANK).unwrap();
            let mut crank = (f32::MAX, Vec3::ZERO);
            for pr in &m.nodes[node].primitives {
                for q in &pr.positions {
                    let q = Vec3::from(*q);
                    // The axle runs through the shell.
                    if q.y.hypot_st(q.z) < 0.030 && q.x.abs() < 0.075 {
                        continue;
                    }
                    for k in 0..36 {
                        let turned = Quat::from_rotation_x(k as f32 / 36.0 * TAU) * q;
                        let e = s.frame.distance(f.bb + turned);
                        if e < crank.0 {
                            crank = (e, turned);
                        }
                    }
                }
            }
            println!(
                "{name}: tyre {:.1} mm, cranks and rings {:.1} mm from the frame at {}",
                tyre * 1e3,
                crank.0 * 1e3,
                crank.1
            );
            assert!(crank.0 > 0.0015, "{name}: {crank:?} to the cranks");
        }
    }

    /// The seat post slides in the seat tube without coming out at its
    /// sides, wherever the rider's height sets the saddle, and stays 1.5 mm
    /// under its skin: 10 km from a world's origin a point's place is
    /// rounded to 1 mm, and the post of the time-trial bike, 1.3 mm under
    /// it, showed through in the ride's pictures.
    #[test]
    fn the_seat_post_stays_in_the_seat_tube() {
        for (name, _, _, f, s) in eight() {
            let rim = f.bb + f.seat_dir * (s.lines.cluster + s.lines.stub);
            let high = f.saddle - Vec3::Y * 0.035 + Vec3::Z * -0.025 - f.bb;
            for level in [Level::Close, Level::Group] {
                let frame = tris_of(&all_nets(&s, level));
                let post = post_bar(&s, &f, high.dot(f.seat_dir), level);
                // How far a point on the post is from the frame's skin
                // round it, straight out (negative: it is out of it).
                let mut least = (f32::MAX, 0.0, 0);
                for i in 0..=40 {
                    for a in 0..16 {
                        let phi = (a as f32 + 0.5) / 16.0 * TAU;
                        let at = i as f32 / 40.0;
                        let (q, out) = (post.point(at, phi), post.out_of(at, phi));
                        for k in -4..=4 {
                            let up = k as f32 * 0.25 * crate::pose::MAX_SADDLE_OFFSET_M;
                            let q = q + f.seat_dir * up;
                            let deep = (rim - q).dot(f.seat_dir);
                            if !(0.004..0.4).contains(&deep) {
                                continue;
                            }
                            let from = q - out * 0.006;
                            let room = frame
                                .iter()
                                .filter_map(|t| hit(from, out, &t.0))
                                .filter(|d| *d < 0.05)
                                .fold(f32::MIN, f32::max)
                                - 0.006;
                            // (Down in the joint at the bracket no skin is
                            // so near.)
                            if room > -1.0 && room < least.0 {
                                least = (room, deep, k);
                            }
                        }
                    }
                }
                println!(
                    "{name} {level:?}: the post {:.1} mm under the skin",
                    least.0 * 1e3
                );
                assert!(least.0 > 0.0015, "{name} {level:?}: {least:?}");
            }
        }
    }

    /// How far along `out` the ray from `o` meets the triangle.
    fn hit(o: Vec3, out: Vec3, t: &[Vec3; 3]) -> Option<f32> {
        let (a, b) = (t[1] - t[0], t[2] - t[0]);
        let p = out.cross(b);
        let det = a.dot(p);
        if det.abs() < 1e-12 {
            return None;
        }
        let v = o - t[0];
        let u = v.dot(p) / det;
        let q = v.cross(a);
        let w = out.dot(q) / det;
        let far = b.dot(q) / det;
        (u >= 0.0 && w >= 0.0 && u + w <= 1.0 && far > 0.0).then_some(far)
    }

    /// The rider on every bike (a default rider, seated on the hoods and in
    /// the drops, through a crank turn): no vertex of the rider – knees,
    /// thighs, heels – inside the frame or the fork.
    #[test]
    fn the_rider_clears_every_frame() {
        let r = rider::build(rider::Detail::High);
        let low = rider::build(rider::Detail::Low);
        let shown = rider::base_visible();
        for (name, _, _, _, s) in eight() {
            let v: &[&str] = if name == "newkit" {
                &[crate::livery::FRAME_VARIANT]
            } else {
                &[]
            };
            let p = ProfileId::ALL
                .into_iter()
                .find(|p| format!("{p:?}") == name)
                .unwrap_or(ProfileId::RoadAero);
            let bike = BikeRig::from_model(&build_with(p, &r, &low, v)).unwrap();
            let rider = RiderRig::from_model(&r).unwrap();
            let fit = Fit::new(&rider, &bike);
            let mut nearest = (f32::MAX, String::new());
            for (drops, k) in [0.0f32, 1.0]
                .into_iter()
                .flat_map(|dr| (0..8).map(move |k| (dr, k)))
            {
                let params = PoseParams {
                    crank: k as f32 / 8.0 * TAU,
                    drops,
                    ..Default::default()
                };
                let mut posed = r.clone();
                pose::pose(&rider, &bike, &fit, &params).apply(&mut posed);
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
                    for q in node.primitives.iter().flat_map(|p| &p.positions) {
                        let q = w.transform_point3(Vec3::from(*q));
                        if q.x.abs() > 0.13
                            || s.frame.at_least(q).min(s.fork.at_least(q)) > nearest.0
                        {
                            continue;
                        }
                        let e = s.frame.distance(q).min(s.fork.distance(q));
                        if e < nearest.0 {
                            nearest = (e, format!("{} at crank {k}, drops {drops}", node.name));
                        }
                    }
                }
            }
            println!("{name}: {:.1} mm, {}", nearest.0 * 1e3, nearest.1);
            assert!(nearest.0 > 0.0, "{name}: {nearest:?}");
            assert!(nearest.0 < 0.12, "{name}: the rider is not on the bike");
        }
    }
}
