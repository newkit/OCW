//! Saddles, their rails and clamps at the close level (spec 14 Phase 15,
//! 15T *Cockpit, saddle and small parts*).
//!
//! The saddle's anchor is where the sit bones rest; the saddle and its post
//! move with the rider's saddle height, so everything here hangs in the
//! saddle's node. The dropper post's outer tube stays in the frame
//! ([`dropper`], the bike's node).

use glam::Vec3;

use super::cockpit::turned;
use super::drivetrain::cast;
use super::frame::{self, FrameShape, lathe};
use super::surface::{Sweep, Tube, oval, round};
use super::{Bars, Design, Frame, Kit, Level};
use crate::finish::Finish;
use crate::mesh::Parts;

/// A station along a saddle's middle: how far behind the anchor, half its
/// width there, the height of its top (m).
type Station = (f32, f32, f32);

/// The shape of a bike's saddle.
struct Shell {
    at: Vec<Station>,
    /// How deep the channel down its middle is.
    channel: f32,
    /// Half the channel's width.
    slot: f32,
    /// How far its edge hangs below its top at the wings and at the nose.
    hang: [f32; 2],
}

fn shell(d: &Design, kit: &Kit) -> Shell {
    if d.folding {
        // The city bike's sprung saddle: broad and soft.
        return Shell {
            at: vec![
                (0.0930, 0.040, 0.0010),
                (0.0885, 0.070, 0.0060),
                (0.0740, 0.092, 0.0085),
                (0.0480, 0.099, 0.0080),
                (0.0150, 0.090, 0.0050),
                (-0.0200, 0.066, 0.0020),
                (-0.0550, 0.045, 0.0000),
                (-0.0900, 0.033, -0.0010),
                (-0.1250, 0.027, -0.0020),
                (-0.1530, 0.023, -0.0040),
                (-0.1680, 0.015, -0.0080),
                (-0.1740, 0.005, -0.0130),
            ],
            channel: 0.0025,
            slot: 0.012,
            hang: [0.030, 0.026],
        };
    }
    let mut at: Vec<Station> = vec![
        (0.0830, 0.030, 0.0020),
        (0.0790, 0.053, 0.0055),
        (0.0660, 0.067, 0.0072),
        (0.0430, 0.0715, 0.0062),
        (0.0130, 0.067, 0.0038),
        (-0.0200, 0.052, 0.0010),
        (-0.0550, 0.0355, -0.0012),
        (-0.0900, 0.0265, -0.0026),
        (-0.1250, 0.0225, -0.0034),
        (-0.1570, 0.0205, -0.0046),
        (-0.1780, 0.0175, -0.0070),
        (-0.1890, 0.0115, -0.0110),
        (-0.1930, 0.0040, -0.0150),
    ];
    let mut channel = 0.0045;
    if kit.short_nose || d.bars == Bars::Aero {
        // Shorter and broader at the front, the channel open to the nose.
        let (cut, wide) = if kit.short_nose {
            (0.035, 0.0070)
        } else {
            (0.020, 0.0050)
        };
        for s in at.iter_mut().filter(|s| s.0 < -0.01) {
            let t = ((-0.01f32 - s.0) / 0.183).clamp(0.0, 1.0);
            s.0 += cut * t;
            s.1 += wide * t * (1.0 - 0.6 * t.powi(6));
        }
        channel = 0.0065;
    }
    Shell {
        at,
        channel,
        slot: 0.0095,
        hang: [0.0215, 0.0190],
    }
}

/// The saddle at the close level: the padded shell with its channel, the
/// two rails it hangs on, the clamp on the post's head, the post.
pub(super) fn build(p: &mut Parts, d: &Design, kit: &Kit, f: &Frame, shape: &FrameShape) {
    let s = f.saddle;
    let sh = shell(d, kit);
    p.pen(Finish::Cover);
    skin(p, s, &sh);
    // Where the post's head carries the rails (`bike_parts`' post top).
    p.pen(Finish::Polished);
    let (rail_y, rail_z) = (-0.0365f32, -0.025f32);
    let nose = sh.at[sh.at.len() - 1].0;
    let tail = sh.at[0].0;
    for x in [-1.0f32, 1.0] {
        let q = |a: f32, y: f32, z: f32| s + Vec3::new(x * a, y, z);
        let line = Tube::new(Sweep {
            path: &[
                q(0.0330, -0.0120, tail - 0.026),
                q(0.0300, -0.0240, tail - 0.034),
                q(0.0225, rail_y + 0.0005, tail - 0.052),
                q(0.0220, rail_y, 0.010),
                q(0.0220, rail_y, rail_z - 0.038),
                q(0.0205, rail_y + 0.0030, nose + 0.078),
                q(0.0130, -0.0255, nose + 0.048),
                q(0.0095, -0.0130, nose + 0.026),
            ],
            front: Vec3::X,
            secs: &[(0.0, round(3.5))],
            k: [0.0; 2],
        });
        let n = 9;
        let pts: Vec<Vec3> = (0..=n).map(|i| line.frame(i as f32 / n as f32).0).collect();
        p.slot("metal").sweep(&pts, &vec![0.0035; n + 1], 5, false);
    }
    // Its sockets in the shell: one at the nose, two under the wings.
    p.pen(Finish::Plastic);
    let socket = |p: &mut Parts, at: Vec3, axis: Vec3, r: f32, h: f32| {
        lathe(
            p.slot("component"),
            at,
            axis,
            &[(0.0, 0.0), (0.0, 0.85 * r), (h, r)],
            8,
        );
    };
    for x in [-1.0f32, 1.0] {
        socket(
            p,
            s + Vec3::new(x * 0.0305, -0.0235, tail - 0.0345),
            Vec3::new(x * 0.18, 0.86, 0.48).normalize(),
            0.0068,
            0.012,
        );
    }
    cast(
        p,
        "component",
        Sweep {
            path: &[
                s + Vec3::new(0.0, -0.0235, nose + 0.050),
                s + Vec3::new(0.0, -0.0170, nose + 0.024),
            ],
            front: Vec3::Y,
            secs: &[(0.0, oval(18.0, 4.6, 3.0)), (1.0, oval(13.0, 5.0, 3.0))],
            k: [0.0; 2],
        },
        8,
        1,
        0.0012,
    );
    p.pen(Finish::Polished);
    if d.folding {
        springs(p, s, tail);
    }
    p.pen(Finish::Satin);
    clamp(p, s + Vec3::new(0.0, rail_y, rail_z));
    p.pen(Finish::Own);
    let slot = if kit.carbon_post {
        "carbon"
    } else if d.folding {
        "chrome"
    } else {
        "component"
    };
    let top = f.saddle - Vec3::Y * 0.035 + Vec3::Z * -0.025;
    frame::seat_post(p, shape, f, top - f.seat_dir * 0.0085, slot, Level::Close);
}

/// A group's saddle across: points over its top and back under it.
const GROUP_TOP: [f32; 4] = [-1.0, -0.58, 0.58, 1.0];
const GROUP_UNDER: [f32; 2] = [0.80, -0.80];

/// The saddle of a bike in a group: the same shell from fewer stations.
/// Returns where its tail and its nose are behind the anchor (m).
pub(super) fn group(p: &mut Parts, d: &Design, kit: &Kit, f: &Frame) -> (f32, f32) {
    let mut sh = shell(d, kit);
    let n = sh.at.len();
    let ends = (sh.at[0].0, sh.at[n - 1].0);
    let keep: &[usize] = if d.folding {
        &[0, 2, 3, 5, 7, 9, 11]
    } else {
        &[0, 2, 3, 5, 7, 10, 12]
    };
    sh.at = keep.iter().map(|i| sh.at[*i]).collect();
    // Its highest point is where the pads of the riders' shorts are fitted
    // (`the_rig_is_where_it_was`): that height is kept.
    let top = if d.folding { 0.008_904 } else { 0.005_021 };
    let mut trial = Parts::new();
    net(&mut trial, Vec3::ZERO, &sh, &GROUP_TOP, &GROUP_UNDER);
    let high = trial
        .shapes()
        .flat_map(|(_, s)| s.positions.iter().map(|v| v.y))
        .fold(f32::MIN, f32::max);
    for s in &mut sh.at {
        s.2 += top - high;
    }
    p.pen(Finish::Cover);
    net(p, f.saddle, &sh, &GROUP_TOP, &GROUP_UNDER);
    ends
}

/// The shell: a closed net round the saddle from its tail to its nose, the
/// channel sunk down its middle, its edge turned under.
fn skin(p: &mut Parts, s: Vec3, sh: &Shell) {
    const TOP: [f32; 9] = [-1.0, -0.86, -0.58, -0.22, 0.0, 0.22, 0.58, 0.86, 1.0];
    const UNDER: [f32; 4] = [0.93, 0.50, -0.50, -0.93];
    net(p, s, sh, &TOP, &UNDER);
}

/// Its points across (0: the middle, 1: the edge), over the `top` and back
/// `under`.
fn net(p: &mut Parts, s: Vec3, sh: &Shell, top: &[f32], under: &[f32]) {
    let n = top.len() + under.len();
    let widest = sh.at.iter().fold(0.0f32, |m, s| m.max(s.1));
    let (first, last) = (sh.at[0].0, sh.at[sh.at.len() - 1].0);
    let mut verts: Vec<Vec3> = Vec::new();
    for &(z, w, y) in &sh.at {
        // 0 at the wings, 1 at the nose.
        let t = ((first - z) / (first - last)).clamp(0.0, 1.0);
        let along = (t * 1.7).min(1.0);
        let hang = sh.hang[0] + (sh.hang[1] - sh.hang[0]) * along;
        // It ends round at both ends: less deep there.
        let end = (1.0 - ((t - 0.5) * 2.0).abs().powi(14)).max(0.0);
        let hang = hang * (0.42 + 0.58 * end);
        // The channel fades out towards the ends.
        let open = ((t - 0.06) / 0.12).clamp(0.0, 1.0) * ((0.97 - t) / 0.12).clamp(0.0, 1.0);
        // The tail's middle stands back, its wings run forward.
        let bow = 0.020 * (1.0 - (t / 0.10)).clamp(0.0, 1.0);
        // (By how far out a point is, so that the rows do not cross.)
        let back = |x: f32| bow * (x / widest) * (x / widest);
        let droop = 0.0075 * (1.0 - along) + 0.0045 * along;
        for &u in top {
            let a = u.abs();
            let x = if a == 0.22 {
                // The channel's shoulders.
                u.signum() * (sh.slot * 1.35).min(0.42 * w)
            } else {
                u * w
            };
            let v = x / w;
            let mut h = y - droop * v.abs().powf(2.4);
            if a == 0.0 {
                h -= sh.channel * open;
            }
            if a == 1.0 {
                h -= 0.30 * hang;
            }
            verts.push(s + Vec3::new(x, h, z - back(x)));
        }
        for &u in under {
            let edge = u.abs() > 0.75;
            let h = y - droop - if edge { hang } else { 0.72 * hang };
            verts.push(s + Vec3::new(u * w, h, z - back(u * w)));
        }
    }
    let rows = sh.at.len();
    let mut tris = Vec::new();
    for i in 0..rows - 1 {
        for k in 0..n {
            let j = (k + 1) % n;
            let (a, b, c, d) = (
                (i * n + k) as u32,
                (i * n + j) as u32,
                ((i + 1) * n + j) as u32,
                ((i + 1) * n + k) as u32,
            );
            // Over the top towards +x, on towards the nose (−z).
            tris.extend([[a, b, c], [a, c, d]]);
        }
    }
    // Both ends: the top's points and the lower edge's, like a zip.
    let low: Vec<usize> = (0..top.len())
        .map(|i| {
            let nearest = |k: &usize| (under[*k] - top[i]).abs();
            let k = (0..under.len()).min_by(|a, b| nearest(a).total_cmp(&nearest(b)));
            top.len() + k.expect("an underside")
        })
        .collect();
    for (row, back) in [(0usize, true), (rows - 1, false)] {
        let v = |k: usize| (row * n + k) as u32;
        for i in 0..top.len() - 1 {
            let mut put = |[a, b, c]: [u32; 3]| {
                tris.push(if back { [a, c, b] } else { [a, b, c] });
            };
            put([v(i), v(i + 1), v(low[i])]);
            if low[i + 1] != low[i] {
                put([v(i + 1), v(low[i + 1]), v(low[i])]);
            }
        }
    }
    p.slot("component").add_smooth(&verts, &tris);
}

/// The clamp round the rails about `c` (their middle there): a cradle
/// across below them, a yoke above, a bolt before and one behind.
fn clamp(p: &mut Parts, c: Vec3) {
    let half = Vec3::X * 0.0285;
    cast(
        p,
        "metal",
        Sweep {
            path: &[c - half - Vec3::Y * 0.0058, c + half - Vec3::Y * 0.0058],
            front: Vec3::Y,
            secs: &[(0.0, oval(16.5, 5.4, 2.8))],
            k: [0.0; 2],
        },
        10,
        1,
        0.0012,
    );
    cast(
        p,
        "metal",
        Sweep {
            path: &[c - half + Vec3::Y * 0.0040, c + half + Vec3::Y * 0.0040],
            front: Vec3::Y,
            secs: &[(0.0, oval(11.5, 3.2, 3.0))],
            k: [0.0; 2],
        },
        8,
        1,
        0.0,
    );
    for z in [-0.0195f32, 0.0195] {
        // Its nut above, its head below, the shank between them.
        let at = c + Vec3::new(0.0, -0.0185, z);
        lathe(
            p.slot("metal"),
            at,
            Vec3::Y,
            &[
                (0.0, 0.0),
                (0.0, 0.0040),
                (0.0052, 0.0040),
                (0.0052, 0.0024),
                (0.0215, 0.0024),
            ],
            6,
        );
        // The yoke's ear round it.
        p.slot("metal").tube(
            c + Vec3::new(0.0, 0.0034, z * 1.10),
            c + Vec3::new(0.0, 0.0034, z * 0.45),
            0.0040,
            0.0048,
            6,
            true,
        );
    }
}

/// The two coil springs under a city saddle's back.
fn springs(p: &mut Parts, s: Vec3, tail: f32) {
    const COILS: usize = 5;
    for x in [-1.0f32, 1.0] {
        let top = s + Vec3::new(x * 0.0480, -0.0200, tail - 0.030);
        let foot = s + Vec3::new(x * 0.0380, -0.0640, tail - 0.046);
        let axis = (foot - top).normalize();
        let long = top.distance(foot);
        // Its wire, turn over turn: a bellows of round ridges.
        let mut runs: Vec<Vec<(f32, f32)>> = vec![vec![(0.0, 0.0), (0.0, 0.0120)]];
        for i in 0..COILS {
            let (a, w) = (long * i as f32 / COILS as f32, long / COILS as f32);
            runs.push(vec![
                (a, 0.0096),
                (a + 0.22 * w, 0.0126),
                (a + 0.58 * w, 0.0126),
                (a + 0.80 * w, 0.0096),
                (a + w, 0.0096),
            ]);
        }
        runs.push(vec![(long, 0.0096), (long, 0.0)]);
        let runs: Vec<&[(f32, f32)]> = runs.iter().map(Vec::as_slice).collect();
        turned(p.slot("metal"), top, axis, &runs, 9);
        // The bow that carries it from the rail.
        cast(
            p,
            "metal",
            Sweep {
                path: &[
                    foot + axis * 0.001,
                    s + Vec3::new(x * 0.0300, -0.0640, -0.002),
                    s + Vec3::new(x * 0.0220, -0.0500, -0.030),
                    s + Vec3::new(x * 0.0215, -0.0405, -0.036),
                ],
                front: Vec3::Y,
                secs: &[(0.0, oval(6.5, 1.6, 3.0)), (1.0, oval(4.5, 1.6, 3.0))],
                k: [0.0; 2],
            },
            6,
            7,
            0.0004,
        );
    }
}

/// The dropper post's outer tube in the frame of a mountain bike, with the
/// seal its inner one slides through (the bike's node: it stays when the
/// saddle moves).
pub(super) fn dropper(p: &mut Parts, f: &Frame, shape: &FrameShape) {
    let r = shape.lines.post.a;
    turned(
        p.slot("component"),
        shape.seat_top - f.seat_dir * 0.004,
        f.seat_dir,
        &[
            &[(0.0, r + 0.0016), (0.0440, r + 0.0016)],
            &[(0.0440, r + 0.0016), (0.0440, r + 0.0036)],
            &[(0.0440, r + 0.0036), (0.0590, r + 0.0036)],
            &[(0.0590, r + 0.0036), (0.0610, r - 0.0004)],
        ],
        16,
    );
}
