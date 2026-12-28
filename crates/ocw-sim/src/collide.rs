//! Rider collisions (spec §14 Phase 12, 12B / 12C): footprints, contact
//! detection and the response – soft bumps (separation, an inelastic
//! exchange of momentum, a wobble) and crashes (thresholds by contact
//! type, a deterministic choice of who falls, fallen bikes as obstacles).
//!
//! Pure and deterministic (no random numbers; ties are broken by a seed
//! from the tick and the rider ids), so the server, replays and the
//! client agree; builds for wasm32. [`crate::session::Session`] gathers the
//! bodies after the physics step and applies the [`Response`]s.
//!
//! Bodies live in a common plane: the **path frame** (x = distance along
//! the route `s`, y = lateral offset `d`, the road along +x) when all
//! riders share one route, or **world space** (x, z) in free ride, where
//! riders ride their own paths (12B: different edges, junctions). Each
//! body carries its road's direction there, so corrections go back into
//! its own (Δs, Δd).

use ocw_core::RiderId;
use ocw_world::network::splitmix;
use std::collections::BTreeMap;
use std::sync::Arc;

use ocw_core::SIM_DT;
use ocw_world::TileKey;
pub use ocw_world::obstacles::ObstacleKind;
use ocw_world::obstacles::{
    MAX_POINT_RADIUS_M, PointShapes, Shape, ShapePart, Solid, TileIndex, WorldObstacles,
};
use ocw_world::woods::{MAX_TRUNK_RADIUS_M, Stored, Trunk, WoodCell, Woods};

/// The solid footprint of a prop from its model file's collision proxies
/// (`col_*`, read in both forms – a mesh's bounds or a scaled empty –
/// while 15H Q9 is open; [`ocw_assets::props::proxies`]), in the model's
/// frame: a file with posts (cylinder or capsule proxies) is a post at
/// its point as wide as its widest one – the bars of a gate and the arm
/// of a lift gate swing and stay open, as before; a file of boxes only
/// (a concrete block, a cycle barrier's rails, a lamp's pole) collides
/// with its boxes where they stand.
pub fn shape_of_model(m: &ocw_assets::model::Model) -> Vec<ShapePart> {
    let proxies = ocw_assets::props::proxies(m);
    let post = proxies
        .iter()
        .filter(|p| p.shape != "box")
        .map(|p| f64::from(p.half.x.max(p.half.z)))
        .fold(None, |a: Option<f64>, r| Some(a.map_or(r, |a| a.max(r))));
    if let Some(r) = post {
        return vec![ShapePart::circle(r)];
    }
    proxies
        .iter()
        .map(|p| ShapePart {
            round: false,
            centre: [f64::from(p.centre.x), f64::from(p.centre.z)],
            half: [f64::from(p.half.x), f64::from(p.half.z)],
        })
        .collect()
}

/// The point obstacles' footprints from their model files (spec 15H /
/// 15N; [`shape_of_model`]), read once: what the server and the client's
/// prediction collide with (kinds without a file – trees – keep
/// [`ObstacleKind::radius_m`]).
pub fn props_shapes() -> &'static PointShapes {
    static SHAPES: std::sync::OnceLock<PointShapes> = std::sync::OnceLock::new();
    SHAPES.get_or_init(|| {
        PointShapes::new(
            ObstacleKind::ALL
                .iter()
                .filter(|k| !k.is_line())
                .filter_map(|&k| {
                    let id = k.model_id()?;
                    let parts = shape_of_model(&ocw_assets::shipped::model(id));
                    (!parts.is_empty()).then_some((k, parts))
                })
                .collect(),
        )
    })
}

/// Footprint of a rider and bike (m): wheelbase plus wheels, handlebar
/// width (12B). The default road bike; every profile uses it for now.
pub const BODY_LENGTH_M: f64 = 1.75;
pub const BODY_WIDTH_M: f64 = 0.5;
/// The wheels inside the footprint: its front and rear 0.35 m.
pub const WHEEL_ZONE_M: f64 = 0.35;
/// Footprint of a fallen rider and bike lying on the road (m, 12B chain
/// crashes).
pub const FALLEN_LENGTH_M: f64 = 1.8;
pub const FALLEN_WIDTH_M: f64 = 1.0;
/// Riders on one route are only tested against neighbours this close
/// along it (m, 12B).
pub const NEIGHBOUR_WINDOW_M: f64 = 3.0;

/// Crash thresholds (12B), closing speed along the contact normal (m/s):
/// rider against rider (9 km/h) …
pub const CRASH_RIDER_MPS: f64 = 2.5;
/// … against a solid object or a fallen bike (12.6 km/h) …
pub const CRASH_OBJECT_MPS: f64 = 3.5;
/// … a front wheel into another rider's rear wheel with a lateral overlap
/// (the relative speed of the wheels), …
pub const WHEEL_TOUCH_MPS: f64 = 1.0;
/// … or at any speed while leaning more than 10° into the other rider
/// (hooking a wheel, rad) …
pub const HOOK_LEAN_RAD: f64 = 0.1745;
/// … head-on (opposite directions) …
pub const HEAD_ON_MPS: f64 = 1.5;
/// … and the rider in front of a rear-end hit falls too above this.
pub const REAR_END_LEADER_MPS: f64 = 4.0;
/// A hard side hit brings both riders down above this; between
/// [`CRASH_RIDER_MPS`] and it only the rider who was hit falls.
pub const BOTH_FALL_SIDE_MPS: f64 = 3.5;

/// Soft bumps: restitution of the normal impulse (almost fully inelastic)
/// and the friction between shoulders / bars along the contact.
pub const RESTITUTION: f64 = 0.1;
pub const FRICTION: f64 = 0.3;
/// The wobble after a bump: a lean oscillation of ±3–6° over 0.6 s (12B).
pub const WOBBLE_S: f64 = 0.6;
pub const WOBBLE_MIN_RAD: f64 = 0.052;
pub const WOBBLE_MAX_RAD: f64 = 0.105;
/// Its frequency (Hz): about two swings in the 0.6 s.
pub const WOBBLE_HZ: f64 = 3.3;

/// Crash sequence (12C): falling, down by impact energy, remount (s).
pub const FALL_S: f64 = 0.8;
pub const DOWN_MIN_S: f64 = 2.0;
pub const DOWN_MAX_S: f64 = 8.0;
pub const REMOUNT_S: f64 = 1.5;
/// Impact energy that keeps a rider down for [`DOWN_MAX_S`] (J: two
/// 80 kg riders meeting at 8 m/s).
pub const DOWN_REF_ENERGY_J: f64 = 1280.0;

/// The collision model in force (12A, 12G).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    /// Riders pass through each other (only the road edge holds them).
    #[default]
    Off,
    /// Soft bumps only, no crashes (group rides, Phase 12 Q2).
    Soft,
    /// The full model: bumps and crashes (races, free riding).
    Full,
}

impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Mode::Off => "off",
            Mode::Soft => "soft bumps only",
            Mode::Full => "on",
        }
    }

    pub fn on(self) -> bool {
        self != Mode::Off
    }
}

/// How two bodies touched (12B).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContactKind {
    /// Side by side (a shoulder rub, bars touching).
    Side,
    /// Wheel beside wheel (both contact points in a wheel zone, from the side).
    WheelToWheel,
    /// A front wheel into another rider's rear wheel with a lateral overlap.
    WheelTouch,
    /// Ridden into from behind (front wheel squarely into the rear wheel).
    RearEnd,
    /// Opposite directions.
    HeadOn,
    /// Against an obstacle: a fallen rider and bike.
    Object,
    /// Against the world (K3): a tree, building, wall, fence, barrier,
    /// bridge railing or tunnel wall – solid, crash at [`CRASH_OBJECT_MPS`].
    World(ObstacleKind),
    /// Into the road edge at more than [`EDGE_HIT_RAD`] to the road: a hit
    /// on a wall (12B).
    RoadEdge,
    /// The tyres let go on a slippery road (spec §14 Phase 9 S6 → 12B):
    /// leaning further than the grip holds for too long ([`skid`]).
    Slide,
    /// Slipped on wet leaves in a corner (spec 4.6.2 Q6, `crate::leaves`;
    /// only with damage on and never in group rides).
    Leaves,
    /// A road vehicle (spec 14 Phase 18, 18B, Q4): a car that could not
    /// stop in time hit the rider, or the rider steered into it
    /// ([`vehicle_hit`]).
    Vehicle,
}

impl ContactKind {
    pub fn label(self) -> &'static str {
        match self {
            ContactKind::Side => "side",
            ContactKind::WheelToWheel => "wheel to wheel",
            ContactKind::WheelTouch => "wheel touch",
            ContactKind::RearEnd => "rear-end",
            ContactKind::HeadOn => "head-on",
            ContactKind::Object => "fallen bike",
            ContactKind::World(k) => k.label(),
            ContactKind::RoadEdge => "road edge",
            ContactKind::Slide => "slid out",
            ContactKind::Leaves => "wet leaves",
            ContactKind::Vehicle => "vehicle",
        }
    }
}

/// One rider (or a fallen rider and bike) in the common plane.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Body {
    pub id: RiderId,
    /// Centre of the footprint (m).
    pub pos: [f64; 2],
    /// Unit direction of the road at the body (the path frame: +x).
    pub road: [f64; 2],
    /// Direction of travel relative to the road (rad, positive = right).
    pub heading: f64,
    /// Speed along the heading (m/s).
    pub speed: f64,
    /// Lean (rad, positive = right): hooking a wheel.
    pub lean: f64,
    /// Rider plus bike (kg).
    pub mass: f64,
    /// Lying on the road: an immovable obstacle ([`FALLEN_LENGTH_M`] ×
    /// [`FALLEN_WIDTH_M`], along the road).
    pub fallen: bool,
    /// Steered by hand (or a chaotic bot's mistake): may cause crashes.
    /// Two autodrive riders never bring each other down – autodrive never
    /// causes a collision by its own move (12D) – they only bump.
    pub manual: bool,
    /// The road's grip under the body relative to dry asphalt (spec §14
    /// Phase 9 S6: 1 = dry, wet 0.75, snow 0.55, ice 0.4; 1 when the
    /// weather does not affect the physics): the crash thresholds scale
    /// with it ([`crash_scale`]).
    pub grip: f64,
}

impl Body {
    /// A riding body on a route's path frame.
    pub fn on_path(id: RiderId, s: f64, d: f64, heading: f64, speed: f64, mass: f64) -> Self {
        Self {
            id,
            pos: [s, d],
            road: [1.0, 0.0],
            heading,
            speed,
            lean: 0.0,
            mass,
            fallen: false,
            manual: false,
            grip: 1.0,
        }
    }

    /// Unit vector to the road's right.
    pub fn road_right(&self) -> [f64; 2] {
        right_of(self.road)
    }

    /// Direction the footprint points (the road's for a fallen bike).
    pub fn forward(&self) -> [f64; 2] {
        if self.fallen {
            return self.road;
        }
        let (s, c) = self.heading.sin_cos();
        let r = self.road_right();
        [self.road[0] * c + r[0] * s, self.road[1] * c + r[1] * s]
    }

    /// Half length and half width of the footprint.
    pub fn half(&self) -> (f64, f64) {
        if self.fallen {
            (FALLEN_LENGTH_M / 2.0, FALLEN_WIDTH_M / 2.0)
        } else {
            (BODY_LENGTH_M / 2.0, BODY_WIDTH_M / 2.0)
        }
    }

    /// Velocity in the plane.
    pub fn velocity(&self) -> [f64; 2] {
        if self.fallen {
            return [0.0, 0.0];
        }
        scale(self.forward(), self.speed)
    }

    fn inverse_mass(&self) -> f64 {
        if self.fallen || self.mass <= 0.0 {
            0.0
        } else {
            1.0 / self.mass
        }
    }

    /// The four corners of the footprint (for drawing and tests).
    pub fn corners(&self) -> [[f64; 2]; 4] {
        let f = self.forward();
        let b = right_of(f);
        let (hl, hw) = self.half();
        let at = |l: f64, w: f64| {
            [
                self.pos[0] + f[0] * l + b[0] * w,
                self.pos[1] + f[1] * l + b[1] * w,
            ]
        };
        [at(hl, -hw), at(hl, hw), at(-hl, hw), at(-hl, -hw)]
    }
}

/// Where the bodies live.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Frame {
    /// One route: x = `s`, y = `d`; `loop_m` is the length of a loop
    /// (distances wrap there, so riders a lap apart meet).
    Path { loop_m: Option<f64> },
    /// World positions (x, z): free ride, every rider on an own path.
    World,
}

/// A contact between bodies `a` and `b` (indices into the slice given).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Contact {
    pub a: usize,
    pub b: usize,
    pub kind: ContactKind,
    /// Unit normal from `a` to `b`.
    pub normal: [f64; 2],
    /// Overlap along the normal (m).
    pub depth: f64,
    /// Closing speed along the normal (m/s, ≥ 0); for a wheel touch the
    /// relative speed of the wheels.
    pub closing_mps: f64,
    /// `½ · m_red · v_c²` (J; for an obstacle the rider's mass).
    pub energy_j: f64,
    /// The rider whose front wheel hit (wheel touch, rear-end): `a` or `b`.
    pub follower: Option<usize>,
}

/// What a contact does to one body.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hit {
    pub kind: ContactKind,
    pub other: RiderId,
    pub closing_mps: f64,
    pub energy_j: f64,
    /// Velocity change at the contact in the body's own frame (m/s: along
    /// its heading, to its right): the ragdoll's push (12C, Q5).
    pub impulse: [f64; 2],
}

/// The response of one body to this tick's contacts.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Response {
    /// Push along the body's road (m) and to its right.
    pub ds: f64,
    pub dd: f64,
    /// New speed (m/s; `None`: unchanged).
    pub speed: Option<f64>,
    /// The heading turned away from the other rider (rad; `None`: unchanged).
    pub heading: Option<f64>,
    /// A soft bump: wobble strength (rad) and side (+1 = pushed right).
    pub bump: Option<(f64, f64)>,
    /// A crash: the hardest hit that brought the body down.
    pub crash: Option<Hit>,
    /// The hardest contact that did not bring the body down (a soft bump,
    /// a fallen bike ridden into, the road edge hit gently): the bump's
    /// damage (spec §14 Phase 12E, K4).
    pub touch: Option<Hit>,
}

impl Response {
    pub fn touched(&self) -> bool {
        self.bump.is_some() || self.crash.is_some() || self.ds != 0.0 || self.dd != 0.0
    }
}

fn dot(a: [f64; 2], b: [f64; 2]) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

fn scale(a: [f64; 2], k: f64) -> [f64; 2] {
    [a[0] * k, a[1] * k]
}

fn sub(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    [a[0] - b[0], a[1] - b[1]]
}

fn add(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    [a[0] + b[0], a[1] + b[1]]
}

/// The vector 90° to the right of `v` (as `RoutePoint::right`).
pub fn right_of(v: [f64; 2]) -> [f64; 2] {
    [-v[1], v[0]]
}

/// The offset from `a` to `b` in the frame (wrapped on a loop).
fn delta(a: &Body, b: &Body, frame: Frame) -> [f64; 2] {
    let mut d = sub(b.pos, a.pos);
    if let Frame::Path { loop_m: Some(l) } = frame
        && l > 0.0
    {
        d[0] -= l * (d[0] / l).round();
    }
    d
}

/// Overlap of two footprints (separating axes of the two boxes): the
/// unit normal from `a` to `b` and the depth, `None` if apart. `d` is the
/// offset of `b`'s centre from `a`'s.
pub fn overlap(a: &Body, b: &Body, d: [f64; 2]) -> Option<([f64; 2], f64)> {
    rect_overlap((a.forward(), a.half()), (b.forward(), b.half()), d)
}

/// Overlap of two rectangles (direction of the long side, half length and
/// half width), `d` the offset of `b`'s centre from `a`'s (separating axes).
fn rect_overlap(
    (fa, (hla, hwa)): ([f64; 2], (f64, f64)),
    (fb, (hlb, hwb)): ([f64; 2], (f64, f64)),
    d: [f64; 2],
) -> Option<([f64; 2], f64)> {
    let (ra, rb) = (right_of(fa), right_of(fb));
    let mut best: Option<([f64; 2], f64)> = None;
    for axis in [fa, ra, fb, rb] {
        let pa = hla * dot(fa, axis).abs() + hwa * dot(ra, axis).abs();
        let pb = hlb * dot(fb, axis).abs() + hwb * dot(rb, axis).abs();
        let dist = dot(d, axis);
        let depth = pa + pb - dist.abs();
        if depth <= 0.0 {
            return None;
        }
        if best.is_none_or(|(_, b)| depth < b - 1e-12) {
            let n = if dist >= 0.0 { axis } else { scale(axis, -1.0) };
            best = Some((n, depth));
        }
    }
    best
}

/// Interval of a body's projection on `axis`, relative to point `origin`.
fn projection(body: &Body, origin: [f64; 2], axis: [f64; 2]) -> (f64, f64) {
    let f = body.forward();
    let r = right_of(f);
    let (hl, hw) = body.half();
    let c = dot(sub(body.pos, origin), axis);
    let e = hl * dot(f, axis).abs() + hw * dot(r, axis).abs();
    (c - e, c + e)
}

/// Where along each body (m from its centre, + = forwards) the contact
/// lies: the middle of the overlap region.
fn contact_along(a: &Body, b: &Body, d: [f64; 2], n: [f64; 2]) -> (f64, f64) {
    // Work with `b` moved next to `a` (the wrap of a loop).
    let b_near = Body {
        pos: add(a.pos, d),
        ..*b
    };
    let t = right_of(n);
    let (a0, a1) = projection(a, a.pos, t);
    let (b0, b1) = projection(&b_near, a.pos, t);
    let mid_t = (a0.max(b0) + a1.min(b1)) / 2.0;
    let (_, a_max) = projection(a, a.pos, n);
    let (b_min, _) = projection(&b_near, a.pos, n);
    let mid_n = (a_max + b_min) / 2.0;
    let p = add(a.pos, add(scale(n, mid_n), scale(t, mid_t)));
    (
        dot(sub(p, a.pos), a.forward()),
        dot(sub(p, b_near.pos), b.forward()),
    )
}

/// Which zone of a body a contact `along` its length is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Zone {
    Front,
    Middle,
    Rear,
}

fn zone(body: &Body, along: f64) -> Zone {
    let (hl, _) = body.half();
    if along > hl - WHEEL_ZONE_M {
        Zone::Front
    } else if along < -hl + WHEEL_ZONE_M {
        Zone::Rear
    } else {
        Zone::Middle
    }
}

/// The contact between bodies `ia` and `ib` (offset `d` from `a` to `b`).
pub fn contact(bodies: &[Body], ia: usize, ib: usize, d: [f64; 2]) -> Option<Contact> {
    let (a, b) = (&bodies[ia], &bodies[ib]);
    if a.fallen && b.fallen {
        return None;
    }
    let (n, depth) = overlap(a, b, d)?;
    let (va, vb) = (a.velocity(), b.velocity());
    let rel = sub(va, vb);
    let closing = dot(rel, n).max(0.0);
    let (fa, fb) = (a.forward(), b.forward());
    let (along_a, along_b) = contact_along(a, b, d, n);
    let (za, zb) = (zone(a, along_a), zone(b, along_b));
    let longitudinal = |f: [f64; 2]| dot(n, f).abs() > 0.7;
    let (kind, follower) = if a.fallen || b.fallen {
        (ContactKind::Object, None)
    } else if dot(fa, fb) < -0.5 {
        (ContactKind::HeadOn, None)
    } else if za == Zone::Front && zb == Zone::Rear {
        if longitudinal(fa) {
            (ContactKind::RearEnd, Some(ia))
        } else {
            (ContactKind::WheelTouch, Some(ia))
        }
    } else if zb == Zone::Front && za == Zone::Rear {
        if longitudinal(fb) {
            (ContactKind::RearEnd, Some(ib))
        } else {
            (ContactKind::WheelTouch, Some(ib))
        }
    } else if za != Zone::Middle && zb != Zone::Middle {
        (ContactKind::WheelToWheel, None)
    } else {
        (ContactKind::Side, None)
    };
    // A wheel touch hurts by how fast the wheels rub, not only by the
    // (often small) sideways closing speed.
    let closing_mps = match kind {
        ContactKind::WheelTouch => closing.max(dot(rel, rel).sqrt()),
        _ => closing,
    };
    let m_red = match (a.fallen, b.fallen) {
        (true, _) => b.mass,
        (_, true) => a.mass,
        _ => a.mass * b.mass / (a.mass + b.mass).max(1e-9),
    };
    Some(Contact {
        a: ia,
        b: ib,
        kind,
        normal: n,
        depth,
        closing_mps,
        energy_j: 0.5 * m_red * closing_mps * closing_mps,
        follower,
    })
}

/// Candidate pairs (i < j by index) with the offset from i to j: in the
/// path frame a sort by `s` and neighbours within [`NEIGHBOUR_WINDOW_M`]
/// (O(n log n)), in world space the same along x or z, whichever the
/// riders are spread over more.
pub fn candidates(bodies: &[Body], frame: Frame) -> Vec<(usize, usize, [f64; 2])> {
    let mut out = Vec::new();
    let near = |d: [f64; 2]| dot(d, d) < NEIGHBOUR_WINDOW_M * NEIGHBOUR_WINDOW_M;
    match frame {
        Frame::Path { loop_m } => {
            let key = |b: &Body| match loop_m {
                Some(l) if l > 0.0 => b.pos[0].rem_euclid(l),
                _ => b.pos[0],
            };
            let mut order: Vec<(f64, usize)> = bodies
                .iter()
                .enumerate()
                .map(|(i, b)| (key(b), i))
                .collect();
            order.sort_by(|x, y| x.0.total_cmp(&y.0).then(x.1.cmp(&y.1)));
            let n = order.len();
            let mut push = |i: usize, j: usize| {
                let (i, j) = (i.min(j), i.max(j));
                let d = delta(&bodies[i], &bodies[j], frame);
                if near(d) {
                    out.push((i, j, d));
                }
            };
            for k in 0..n {
                let (s, i) = order[k];
                for &(s2, j) in &order[k + 1..] {
                    if s2 - s > NEIGHBOUR_WINDOW_M {
                        break;
                    }
                    push(i, j);
                }
            }
            // A loop: the last metres meet the first ones.
            if let Some(l) = loop_m.filter(|l| *l > 2.0 * NEIGHBOUR_WINDOW_M) {
                for &(s, i) in order.iter().rev() {
                    if s < l - NEIGHBOUR_WINDOW_M {
                        break;
                    }
                    for &(s2, j) in &order {
                        if s2 + l - s > NEIGHBOUR_WINDOW_M {
                            break;
                        }
                        if i != j {
                            push(i, j);
                        }
                    }
                }
            }
        }
        Frame::World => {
            // The same sweep across the world, along the axis the riders
            // are spread over more.
            let extent = |axis: usize| {
                let (lo, hi) = bodies
                    .iter()
                    .fold((f64::MAX, f64::MIN), |(lo, hi), b: &Body| {
                        (lo.min(b.pos[axis]), hi.max(b.pos[axis]))
                    });
                hi - lo
            };
            let axis = usize::from(extent(1) > extent(0));
            let mut order: Vec<(f64, usize)> = bodies
                .iter()
                .enumerate()
                .map(|(i, b)| (b.pos[axis], i))
                .collect();
            order.sort_unstable_by(|x, y| x.0.total_cmp(&y.0).then(x.1.cmp(&y.1)));
            for (k, &(s, i)) in order.iter().enumerate() {
                for &(s2, j) in &order[k + 1..] {
                    if s2 - s > NEIGHBOUR_WINDOW_M {
                        break;
                    }
                    let (i, j) = (i.min(j), i.max(j));
                    let d = delta(&bodies[i], &bodies[j], frame);
                    if near(d) {
                        out.push((i, j, d));
                    }
                }
            }
        }
    }
    out.sort_by_key(|x| (x.0, x.1));
    out.dedup_by(|x, y| x.0 == y.0 && x.1 == y.1);
    out
}

/// Every contact this tick, in a deterministic order.
pub fn detect(bodies: &[Body], frame: Frame) -> Vec<Contact> {
    candidates(bodies, frame)
        .into_iter()
        .filter_map(|(i, j, d)| contact(bodies, i, j, d))
        .collect()
}

/// A deterministic coin for a contact (no random numbers on the server):
/// from the tick and both rider ids.
pub fn coin(tick: u64, a: RiderId, b: RiderId) -> bool {
    let (lo, hi) = (a.0.min(b.0), a.0.max(b.0));
    splitmix(tick ^ (u64::from(lo) << 32 | u64::from(hi))) & 1 == 1
}

/// Who falls in a contact (12B): `(a falls, b falls)`. Only in
/// [`Mode::Full`]; two autodrive riders never bring each other down.
pub fn fallers(c: &Contact, bodies: &[Body], mode: Mode, tick: u64) -> (bool, bool) {
    if mode != Mode::Full {
        return (false, false);
    }
    let (a, b) = (&bodies[c.a], &bodies[c.b]);
    let v = c.closing_mps;
    // A slippery road brings riders down more easily (S6's grip): every
    // threshold scales with the grip under the riders (1 on a dry road,
    // so the thresholds are exactly the dry ones).
    let g = crash_scale(a.grip.min(b.grip));
    match c.kind {
        ContactKind::Object
        | ContactKind::World(_)
        | ContactKind::RoadEdge
        | ContactKind::Slide
        | ContactKind::Leaves
        | ContactKind::Vehicle => (
            !a.fallen && v >= CRASH_OBJECT_MPS * crash_scale(a.grip),
            !b.fallen && v >= CRASH_OBJECT_MPS * crash_scale(b.grip),
        ),
        _ if !(a.manual || b.manual) => (false, false),
        ContactKind::HeadOn => (v > HEAD_ON_MPS * g, v > HEAD_ON_MPS * g),
        ContactKind::RearEnd => {
            let follower_a = c.follower == Some(c.a);
            let f = v >= CRASH_RIDER_MPS * g;
            let l = v >= REAR_END_LEADER_MPS * g;
            if follower_a { (f, l) } else { (l, f) }
        }
        ContactKind::WheelTouch => {
            let follower_a = c.follower == Some(c.a);
            let (f, l) = if follower_a { (a, b) } else { (b, a) };
            // Leaning into the other rider hooks the wheel at any speed.
            let to_leader = if follower_a {
                c.normal
            } else {
                scale(c.normal, -1.0)
            };
            let side = dot(to_leader, right_of(f.forward())).signum();
            let _ = l;
            let down = v >= WHEEL_TOUCH_MPS * g || f.lean * side > HOOK_LEAN_RAD * g;
            // The rider hit in the rear wheel usually stays up.
            if follower_a {
                (down, false)
            } else {
                (false, down)
            }
        }
        ContactKind::Side | ContactKind::WheelToWheel => {
            if v >= BOTH_FALL_SIDE_MPS * g {
                (true, true)
            } else if v >= CRASH_RIDER_MPS * g {
                // The rider who was hit falls: the one moving less towards
                // the other; a tie by the deterministic coin.
                // Sideways speed over the road towards the other rider.
                let towards = |body: &Body, n: [f64; 2]| {
                    let side = dot(n, body.road_right()).signum();
                    body.speed * body.heading.sin() * side
                };
                let push_a = towards(a, c.normal);
                let push_b = towards(b, scale(c.normal, -1.0));
                if (push_a - push_b).abs() < 0.05 {
                    let heads = coin(tick, a.id, b.id);
                    (heads, !heads)
                } else {
                    (push_a < push_b, push_b < push_a)
                }
            } else {
                (false, false)
            }
        }
    }
}

/// How long a rider stays down after a hit of `energy_j` (12C: 2–8 s).
pub fn down_s(energy_j: f64) -> f64 {
    DOWN_MIN_S + (DOWN_MAX_S - DOWN_MIN_S) * (energy_j / DOWN_REF_ENERGY_J).clamp(0.0, 1.0)
}

/// Wobble strength of a bump at closing speed `v` (rad, 3–6°).
pub fn wobble_strength(v: f64) -> f64 {
    (WOBBLE_MIN_RAD + v * 0.02).clamp(WOBBLE_MIN_RAD, WOBBLE_MAX_RAD)
}

/// The wobble's lean `t` s after a bump of `strength` (rad, signed by
/// `side`): a damped oscillation that is gone after [`WOBBLE_S`].
pub fn wobble(t: f64, strength: f64, side: f64) -> f64 {
    if !(0.0..WOBBLE_S).contains(&t) {
        return 0.0;
    }
    let fade = 1.0 - t / WOBBLE_S;
    side * strength * fade * fade * (2.0 * std::f64::consts::PI * WOBBLE_HZ * t).sin()
}

/// Resolves this tick's contacts (12B): every body's response, in the
/// order of `bodies`. Off: none. Soft bumps push the bodies apart (no
/// overlap left), exchange momentum inelastically along the normal (with
/// friction along the contact) and wobble; hard hits bring riders down
/// (by [`fallers`]).
pub fn resolve(bodies: &[Body], frame: Frame, mode: Mode, tick: u64) -> Vec<Response> {
    let mut out = vec![Response::default(); bodies.len()];
    if mode == Mode::Off {
        return out;
    }
    let contacts = detect(bodies, frame);
    if contacts.is_empty() {
        return out;
    }
    let mut vel: Vec<[f64; 2]> = bodies.iter().map(Body::velocity).collect();
    let mut push: Vec<[f64; 2]> = vec![[0.0, 0.0]; bodies.len()];
    let mut heading: Vec<Option<f64>> = vec![None; bodies.len()];
    for c in &contacts {
        let (a, b) = (&bodies[c.a], &bodies[c.b]);
        let (wa, wb) = (a.inverse_mass(), b.inverse_mass());
        let w = wa + wb;
        if w <= 0.0 {
            continue;
        }
        let n = c.normal;
        // Separation to touching (a hair more), by inverse mass.
        let sep = c.depth + 0.005;
        push[c.a] = sub(push[c.a], scale(n, sep * wa / w));
        push[c.b] = add(push[c.b], scale(n, sep * wb / w));
        // Inelastic exchange along the normal, friction along the contact.
        let before = (vel[c.a], vel[c.b]);
        let vn = dot(sub(vel[c.a], vel[c.b]), n);
        if vn > 0.0 {
            let j = (1.0 + RESTITUTION) * vn / w;
            vel[c.a] = sub(vel[c.a], scale(n, j * wa));
            vel[c.b] = add(vel[c.b], scale(n, j * wb));
            let t = right_of(n);
            let vt = dot(sub(vel[c.a], vel[c.b]), t);
            let jt = (vt / w).clamp(-FRICTION * j, FRICTION * j);
            vel[c.a] = sub(vel[c.a], scale(t, jt * wa));
            vel[c.b] = add(vel[c.b], scale(t, jt * wb));
        }
        // Steer away: a heading towards the other rider is halved.
        for (i, body, towards) in [(c.a, a, n), (c.b, b, scale(n, -1.0))] {
            if !body.fallen {
                let h = heading[i].unwrap_or(body.heading);
                let side = dot(towards, body.road_right());
                if h * side > 0.0 && side.abs() > 0.3 {
                    heading[i] = Some(h * 0.5);
                }
            }
        }
        let (fall_a, fall_b) = fallers(c, bodies, mode, tick);
        for (i, body, other, falls, dv, away) in [
            (c.a, a, b, fall_a, sub(vel[c.a], before.0), scale(n, -1.0)),
            (c.b, b, a, fall_b, sub(vel[c.b], before.1), n),
        ] {
            if body.fallen {
                continue;
            }
            let f = body.forward();
            if falls {
                let hit = Hit {
                    kind: c.kind,
                    other: other.id,
                    closing_mps: c.closing_mps,
                    energy_j: c.energy_j,
                    // The push: the velocity change, at least away from
                    // the other body by a share of the closing speed.
                    impulse: {
                        let push = add(dv, scale(away, 0.3 * c.closing_mps));
                        [dot(push, f), dot(push, right_of(f))]
                    },
                };
                let hardest = out[i].crash.is_none_or(|h| h.energy_j < hit.energy_j);
                if hardest {
                    out[i].crash = Some(hit);
                }
            } else {
                let strength = wobble_strength(c.closing_mps);
                let side = dot(away, body.road_right()).signum();
                let side = if side == 0.0 { 1.0 } else { side };
                if out[i].bump.is_none_or(|(s, _)| s < strength) {
                    out[i].bump = Some((strength, side));
                }
                if out[i].touch.is_none_or(|h| h.energy_j < c.energy_j) {
                    let push = scale(away, c.closing_mps);
                    out[i].touch = Some(Hit {
                        kind: c.kind,
                        other: other.id,
                        closing_mps: c.closing_mps,
                        energy_j: c.energy_j,
                        impulse: [dot(push, f), dot(push, right_of(f))],
                    });
                }
            }
        }
    }
    for (i, body) in bodies.iter().enumerate() {
        if body.fallen {
            continue;
        }
        let r = &mut out[i];
        let p = push[i];
        r.ds = dot(p, body.road);
        r.dd = dot(p, body.road_right());
        let dv = sub(vel[i], body.velocity());
        if dot(dv, dv) > 1e-18 {
            r.speed = Some(dot(vel[i], body.forward()).max(0.0));
        }
        r.heading = heading[i];
    }
    out
}

/// The road edge is hit like a wall when a rider steers into it at more
/// than this angle to the road (rad, 30°; 12B); below it the rider
/// scrapes along it (§5.2.1).
pub const EDGE_HIT_RAD: f64 = std::f64::consts::FRAC_PI_6;

/// A contact of a body with a solid of the world (K3).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StaticContact {
    pub kind: ObstacleKind,
    /// Unit normal from the body into the obstacle.
    pub normal: [f64; 2],
    /// Overlap along the normal (m).
    pub depth: f64,
    /// The body's speed into the obstacle along the normal (m/s, ≥ 0).
    pub closing_mps: f64,
}

/// The contact of `body` (at `pos`, moving with `vel`) with `solid`.
pub fn static_contact(
    body: &Body,
    pos: [f64; 2],
    vel: [f64; 2],
    solid: &Solid,
) -> Option<StaticContact> {
    let f = body.forward();
    let r = right_of(f);
    let (hl, hw) = body.half();
    let (normal, depth) = match solid.shape {
        Shape::Circle { c, r: radius } => {
            let rel = sub(c, pos);
            let (lx, ly) = (dot(rel, f), dot(rel, r));
            let (qx, qy) = (lx.clamp(-hl, hl), ly.clamp(-hw, hw));
            let (dx, dy) = (lx - qx, ly - qy);
            let dist = dx.hypot(dy);
            if dist > 1e-9 {
                if dist >= radius {
                    return None;
                }
                (add(scale(f, dx / dist), scale(r, dy / dist)), radius - dist)
            } else {
                // The centre inside the footprint: out along the shorter way.
                let (px, py) = (hl - lx.abs(), hw - ly.abs());
                if px < py {
                    (scale(f, if lx >= 0.0 { 1.0 } else { -1.0 }), px + radius)
                } else {
                    (scale(r, if ly >= 0.0 { 1.0 } else { -1.0 }), py + radius)
                }
            }
        }
        Shape::Segment { a, b, half } => {
            let ab = sub(b, a);
            let len = dot(ab, ab).sqrt();
            if len < 1e-9 {
                return None;
            }
            let mid = scale(add(a, b), 0.5);
            rect_overlap(
                (f, (hl, hw)),
                (scale(ab, 1.0 / len), (len / 2.0, half.max(0.02))),
                sub(mid, pos),
            )?
        }
    };
    Some(StaticContact {
        kind: solid.kind,
        normal,
        depth,
        closing_mps: dot(vel, normal).max(0.0),
    })
}

/// Resolves a body against the solids of the world around it (K3): it is
/// pushed out of each (no overlap left), loses its speed into the
/// obstacle (restitution [`RESTITUTION`], friction [`FRICTION`] along it)
/// and rides on along it; at [`CRASH_OBJECT_MPS`] or more into it the
/// rider crashes (in [`Mode::Full`]), else wobbles. `max_heading` bounds
/// the heading it rides on with (wild mode's). Off: nothing.
pub fn resolve_static(body: &Body, solids: &[Solid], mode: Mode, max_heading: f64) -> Response {
    let mut out = Response::default();
    if mode == Mode::Off || body.fallen || solids.is_empty() {
        return out;
    }
    let (mut pos, mut vel) = (body.pos, body.velocity());
    let mut hardest: Option<StaticContact> = None;
    let before = vel;
    // A few passes: a corner between two walls pushes out of both.
    for _ in 0..3 {
        let mut any = false;
        for s in solids {
            let Some(c) = static_contact(body, pos, vel, s) else {
                continue;
            };
            any = true;
            pos = sub(pos, scale(c.normal, c.depth + 0.005));
            let vn = dot(vel, c.normal);
            if vn > 0.0 {
                let j = (1.0 + RESTITUTION) * vn;
                vel = sub(vel, scale(c.normal, j));
                let t = right_of(c.normal);
                let vt = dot(vel, t);
                let jt = vt.clamp(-FRICTION * j, FRICTION * j);
                vel = sub(vel, scale(t, jt));
            }
            if hardest.is_none_or(|h| c.closing_mps > h.closing_mps) {
                hardest = Some(c);
            }
        }
        if !any {
            break;
        }
    }
    let Some(c) = hardest else {
        return out;
    };
    let push = sub(pos, body.pos);
    out.ds = dot(push, body.road);
    out.dd = dot(push, body.road_right());
    let along = dot(vel, body.road);
    let side = dot(vel, body.road_right());
    let speed = dot(vel, vel).sqrt();
    if body.speed < 0.0 && along < -0.05 {
        // Backing along it (spec 3.2 *Negative watts reverse*): still
        // backing, the bike's heading kept.
        out.speed = Some(along);
    } else if along <= 0.05 || speed < 0.05 {
        // Stopped by it (head-on, or backed into), or bounced back:
        // standing.
        out.speed = Some(0.0);
    } else {
        out.speed = Some(speed);
        out.heading = Some(side.atan2(along).clamp(-max_heading, max_heading));
    }
    let away = scale(c.normal, -1.0);
    let crash = mode == Mode::Full && c.closing_mps >= CRASH_OBJECT_MPS * crash_scale(body.grip);
    if crash {
        let f = body.forward();
        let push = add(sub(vel, before), scale(away, 0.3 * c.closing_mps));
        out.crash = Some(Hit {
            kind: ContactKind::World(c.kind),
            other: RiderId(0),
            closing_mps: c.closing_mps,
            energy_j: 0.5 * body.mass * c.closing_mps * c.closing_mps,
            impulse: [dot(push, f), dot(push, right_of(f))],
        });
    } else if c.closing_mps > 0.0 {
        let s = dot(away, body.road_right()).signum();
        out.bump = Some((
            wobble_strength(c.closing_mps),
            if s == 0.0 { 1.0 } else { s },
        ));
        let f = body.forward();
        let push = scale(away, c.closing_mps);
        out.touch = Some(Hit {
            kind: ContactKind::World(c.kind),
            other: RiderId(0),
            closing_mps: c.closing_mps,
            energy_j: 0.5 * body.mass * c.closing_mps * c.closing_mps,
            impulse: [dot(push, f), dot(push, right_of(f))],
        });
    }
    out
}

/// Hitting the road edge (12B): a rider stopped by the edge while riding
/// into it at `heading` (rad to the road) with `speed` (m/s) on a road of
/// `grip` (S6; 1 = dry). Above [`EDGE_HIT_RAD`] it is a hit on a wall:
/// the speed into the edge is lost, a crash at [`CRASH_OBJECT_MPS`] (× the
/// [`crash_scale`]) or more (in [`Mode::Full`]), else a wobble; below it
/// the scrape of §5.2.1 (`None`).
pub fn edge_hit(speed: f64, heading: f64, mass: f64, grip: f64, mode: Mode) -> Option<Response> {
    if mode == Mode::Off || heading.abs() <= EDGE_HIT_RAD || speed <= 0.0 {
        return None;
    }
    let closing = speed * heading.abs().sin();
    let along = speed * heading.cos();
    // Towards the edge: + to the right (positive heading).
    let side = heading.signum();
    let after = (along - FRICTION * (1.0 + RESTITUTION) * closing).max(0.0);
    let mut out = Response {
        speed: Some(after),
        heading: Some(0.0),
        ..Default::default()
    };
    if mode == Mode::Full && closing >= CRASH_OBJECT_MPS * crash_scale(grip) {
        // The push in the rider's own frame: the velocity change, at least
        // away from the edge by a share of the closing speed.
        let (sn, cs) = heading.sin_cos();
        let f = [cs, sn];
        let push = add(
            sub([after, 0.0], scale(f, speed)),
            [0.0, -side * 0.3 * closing],
        );
        out.crash = Some(Hit {
            kind: ContactKind::RoadEdge,
            other: RiderId(0),
            closing_mps: closing,
            energy_j: 0.5 * mass * closing * closing,
            impulse: [dot(push, f), dot(push, right_of(f))],
        });
    } else {
        out.bump = Some((wobble_strength(closing), -side));
        out.touch = Some(Hit {
            kind: ContactKind::RoadEdge,
            other: RiderId(0),
            closing_mps: closing,
            energy_j: 0.5 * mass * closing * closing,
            impulse: [0.0, -side * closing],
        });
    }
    Some(out)
}

/// A road vehicle sweeping past a rider it touches drags the rider down
/// above this relative speed along the road (m/s, about 11 km/h), even
/// when the push sideways is gentle (spec 14 Phase 18 T4).
pub const VEHICLE_SWIPE_MPS: f64 = 3.0;

/// The overlap of a rider's footprint with a road vehicle's box (12B with
/// vehicles, spec 18B: the box of the model's `col_box`): the unit normal
/// from the rider into the vehicle and the depth, `None` if apart. Both
/// in world space (x, z), e.g. from `TrafficSim::bodies`.
pub fn vehicle_overlap(
    rider: &Body,
    vehicle: &crate::traffic::VehicleBody,
) -> Option<([f64; 2], f64)> {
    rect_overlap(
        (rider.forward(), rider.half()),
        (vehicle.forward, (vehicle.half_length, vehicle.half_width)),
        sub(vehicle.pos, rider.pos),
    )
}

/// The rider's response to a touch by a road vehicle (spec 18F Q4: a car
/// that cannot stop in time hits the rider; a rider who steers into a
/// car touches it – only with collisions on): the vehicle is far heavier,
/// so the rider takes all of it. `closing_mps` along the contact normal,
/// `relative` the vehicle's velocity relative to the rider in the rider's
/// frame (along, right), `push_side` which way the rider is pushed (+1 =
/// right). A crash in [`Mode::Full`] at [`CRASH_OBJECT_MPS`] (× the
/// grip's [`crash_scale`]) or when the vehicle sweeps past faster than
/// [`VEHICLE_SWIPE_MPS`]; otherwise (and always in [`Mode::Soft`]) a
/// bump with a wobble. Off: nothing. The damage follows the usual rules
/// (12E, only with `ride.damage on`): the hit's kind is
/// [`ContactKind::Vehicle`].
pub fn vehicle_hit(
    body: &Body,
    closing_mps: f64,
    relative: [f64; 2],
    push_side: f64,
    mode: Mode,
) -> Response {
    let mut out = Response::default();
    if mode == Mode::Off || body.fallen {
        return out;
    }
    let side = if push_side < 0.0 { -1.0 } else { 1.0 };
    let swipe = relative[0].abs();
    // The velocity change in the rider's frame: the closing speed along
    // the push, a share of the sweep along the road.
    let impulse = [relative[0] * 0.3, side * closing_mps.max(0.3)];
    let hit = Hit {
        kind: ContactKind::Vehicle,
        other: RiderId(0),
        closing_mps,
        energy_j: 0.5 * body.mass * (closing_mps * closing_mps + 0.1 * swipe * swipe),
        impulse,
    };
    // Pushed out of the vehicle's way, a little.
    out.dd = side * 0.05;
    let scale = crash_scale(body.grip);
    let crash = mode == Mode::Full
        && (closing_mps >= CRASH_OBJECT_MPS * scale || swipe >= VEHICLE_SWIPE_MPS * scale);
    if crash {
        out.crash = Some(hit);
    } else {
        out.bump = Some((wobble_strength(closing_mps.max(swipe * 0.3)), side));
        out.touch = Some(hit);
        // A rear touch takes the rider's speed up to the vehicle's a bit.
        if relative[0] > 0.0 {
            out.speed = Some(body.speed + relative[0] * 0.1);
        }
    }
    out
}

/// Tiles of the obstacle index not used for this long are dropped (s).
pub const WORLD_TILE_KEEP_S: f64 = 30.0;
/// The trunks off the road of a [`WoodCell`] not used for this long are
/// dropped (s; spec 14 Phase 13 Q10 (a)): a rider in a wood keeps the few
/// cells around the last 10 s of riding.
pub const WOOD_CELL_KEEP_S: f64 = 10.0;
/// At most this many cells of trunks are kept (the oldest go first):
/// 2,048 cells of 40 m × 40 m, ~3 km² of dense wood, a few MB at most.
pub const MAX_WOOD_CELLS: usize = 2048;

/// What the package stores of a tile and its planted trees off the road,
/// while cells of it are made ([`WorldCache::trunks_near`]).
#[derive(Debug, Clone, Default)]
struct WoodTile {
    stored: Stored,
    planted: Vec<Trunk>,
}

/// The half thickness of a "Road closed" barrier's board with its legs as
/// a solid (m).
pub const CLOSURE_BOARD_HALF_M: f64 = 0.1;

/// The world's static obstacles (spec §14 Phase 12 K3) and the spatial
/// index of the tiles near riders in wild mode, built when first needed;
/// off the road also the trunks of the drawn trees, made per
/// [`WoodCell`] around the riders there and dropped when they have gone
/// (spec 14 Phase 13 Q10 (a), [`ocw_world::woods`]).
#[derive(Debug, Clone, Default)]
pub struct WorldCache {
    pub world: Option<Arc<WorldObstacles>>,
    /// The drawn trees off the road (`None`: no trunks there).
    pub woods: Option<Arc<Woods>>,
    /// The parked cars while the road traffic is on (spec 18B; `None`:
    /// none).
    pub parked: Option<Arc<crate::traffic::parked::ParkedCars>>,
    /// The boards of the "Road closed" barriers on the road (spec 18D /
    /// 18L): the road network's, replaced when the live events change.
    pub closures: Option<ocw_world::closure_gates::GateHandle>,
    /// Per tile its index (`None`: nothing solid), the tick it was last
    /// used and the tile's version it was built of (streamed street lamps
    /// came or went: built again, [`WorldObstacles::tile_version`]).
    tiles: BTreeMap<TileKey, (Option<Arc<TileIndex>>, u64, u64)>,
    /// The trunks made off the road per cell and the tick last used.
    wood_cells: BTreeMap<WoodCell, (Arc<[Solid]>, u64)>,
    /// The tiles of those cells (what `OBST` stores, the planted trees).
    wood_tiles: BTreeMap<TileKey, (Arc<WoodTile>, u64)>,
    /// Cells made since the start (the tests, the logs).
    wood_made: u64,
}

impl WorldCache {
    pub fn new(world: Option<Arc<WorldObstacles>>) -> Self {
        Self {
            world,
            ..Self::default()
        }
    }

    /// The obstacles and the woods of a road network's world.
    pub fn for_network(net: &ocw_world::RoadNetwork) -> Self {
        let mut w = Self::new(net.obstacles().cloned()).with_woods(net.woods().cloned());
        w.closures = Some(net.closure_gate_handle());
        w
    }

    /// The boards of the barriers on the road reaching into the box (lo,
    /// hi): segments [`CLOSURE_BOARD_HALF_M`] thick.
    pub fn closure_boards(&self, lo: [f64; 2], hi: [f64; 2], out: &mut Vec<Solid>) {
        let Some(h) = &self.closures else {
            return;
        };
        let gates = h.get();
        for g in gates.iter() {
            for (k, (a, b)) in g.boards.iter().flatten().copied().enumerate() {
                let s = Solid {
                    shape: ocw_world::obstacles::Shape::Segment {
                        a,
                        b,
                        half: CLOSURE_BOARD_HALF_M,
                    },
                    kind: ObstacleKind::Barrier,
                    y: None,
                    id: 0xC105_0000_0000_0000
                        ^ ((g.edge as u64) << 8)
                        ^ ((g.along_m.to_bits() >> 20) << 2)
                        ^ k as u64,
                };
                let (l, h) = s.bounds();
                if l[0] <= hi[0] && h[0] >= lo[0] && l[1] <= hi[1] && h[1] >= lo[1] {
                    out.push(s);
                }
            }
        }
    }

    /// The same with the trunks off the road.
    pub fn with_woods(mut self, woods: Option<Arc<Woods>>) -> Self {
        self.woods = woods;
        self.wood_cells.clear();
        self.wood_tiles.clear();
        self
    }

    /// Nothing solid in this world at all.
    pub fn is_empty(&self) -> bool {
        self.world.is_none()
            && self.woods.is_none()
            && self.closures.as_ref().is_none_or(|h| h.get().is_empty())
    }

    /// The trunks off the road whose circles reach into the box (lo, hi)
    /// (spec 14 Phase 13 Q10 (a)): the cells it touches are made from the
    /// drawn trees when first needed (the road-side trees of `OBST` left
    /// out: they come from [`Self::solids_near`]) and kept while used.
    pub fn trunks_near(&mut self, lo: [f64; 2], hi: [f64; 2], tick: u64, out: &mut Vec<Solid>) {
        let Some(woods) = self.woods.clone() else {
            return;
        };
        let m = MAX_TRUNK_RADIUS_M;
        let (lo, hi) = ([lo[0] - m, lo[1] - m], [hi[0] + m, hi[1] + m]);
        for cell in WoodCell::covering(lo, hi, woods.tile_size_m()) {
            let Some(solids) = self.wood_cell(&woods, cell, tick) else {
                continue;
            };
            out.extend(solids.iter().filter(|s| {
                let (a, b) = s.bounds();
                a[0] <= hi[0] && b[0] >= lo[0] && a[1] <= hi[1] && b[1] >= lo[1]
            }));
        }
    }

    /// The trunks of `cell`, made if needed (`None`: its tile is not
    /// loaded – nothing cached, asked again next time).
    fn wood_cell(&mut self, woods: &Woods, cell: WoodCell, tick: u64) -> Option<Arc<[Solid]>> {
        if let Some(e) = self.wood_cells.get_mut(&cell) {
            e.1 = tick;
            if let Some(t) = self.wood_tiles.get_mut(&cell.tile) {
                t.1 = tick;
            }
            return Some(e.0.clone());
        }
        let tile = match self.wood_tiles.get_mut(&cell.tile) {
            Some(t) => {
                t.1 = tick;
                t.0.clone()
            }
            None => {
                if !woods.has_tile(cell.tile) {
                    return None;
                }
                let stored = Stored {
                    cells: self
                        .world
                        .as_ref()
                        .and_then(|w| w.tile_tree_cells(cell.tile)),
                    planted: self
                        .world
                        .as_ref()
                        .map(|w| w.tile_planted_feet(cell.tile))
                        .unwrap_or_default(),
                };
                let planted = woods.planted_trunks(cell.tile, &stored)?;
                let t = Arc::new(WoodTile { stored, planted });
                self.wood_tiles.insert(cell.tile, (t.clone(), tick));
                t
            }
        };
        let size = woods.tile_size_m();
        let mut trunks = woods.grid_trunks(cell, &tile.stored)?;
        trunks.extend(
            tile.planted
                .iter()
                .filter(|t| WoodCell::containing(t.c, size) == cell)
                .copied(),
        );
        let solids: Arc<[Solid]> = trunks
            .into_iter()
            .map(|t| Solid {
                shape: Shape::Circle { c: t.c, r: t.r },
                kind: ObstacleKind::Tree,
                y: None,
                id: t.id,
            })
            .collect();
        self.wood_cells.insert(cell, (solids.clone(), tick));
        self.wood_made += 1;
        if self.wood_cells.len() > MAX_WOOD_CELLS
            && let Some(old) = self
                .wood_cells
                .iter()
                .filter(|(c, _)| **c != cell)
                .min_by_key(|(_, (_, used))| *used)
                .map(|(c, _)| *c)
        {
            // The oldest cell goes (a rider far away, or a long ride).
            self.wood_cells.remove(&old);
        }
        Some(solids)
    }

    /// Cells of trunks off the road in memory.
    pub fn wood_cells(&self) -> usize {
        self.wood_cells.len()
    }

    /// Cells of trunks made so far (made again after a drop counts again).
    pub fn wood_cells_made(&self) -> u64 {
        self.wood_made
    }

    /// The trunks off the road in memory.
    pub fn wood_trunks(&self) -> usize {
        self.wood_cells.values().map(|(s, _)| s.len()).sum()
    }

    /// Approximate memory of the trunks off the road (bytes).
    pub fn wood_bytes(&self) -> usize {
        self.wood_trunks() * std::mem::size_of::<Solid>()
            + self.wood_cells.len() * 64
            + self
                .wood_tiles
                .values()
                .map(|(t, _)| {
                    t.stored.cells.as_ref().map_or(0, |(_, c)| c.len())
                        + t.stored.planted.len() * 8
                        + t.planted.len() * std::mem::size_of::<Trunk>()
                })
                .sum::<usize>()
    }

    /// The solids whose index cells overlap the box (lo, hi), from every
    /// tile it touches (grown by the largest point radius: a pylon in the
    /// next tile still counts), each once.
    pub fn solids_near(&mut self, lo: [f64; 2], hi: [f64; 2], tick: u64, out: &mut Vec<Solid>) {
        let Some(world) = &self.world else {
            return;
        };
        let size = f64::from(world.tile_size_m());
        let m = MAX_POINT_RADIUS_M;
        let (lo, hi) = ([lo[0] - m, lo[1] - m], [hi[0] + m, hi[1] + m]);
        let (a, b) = (TileKey::containing(lo, size), TileKey::containing(hi, size));
        for x in a.x..=b.x {
            for z in a.z..=b.z {
                let key = TileKey { x, z };
                let version = world.tile_version(key);
                let build = || world.tile_index_with(key, props_shapes()).map(Arc::new);
                let entry = self
                    .tiles
                    .entry(key)
                    .or_insert_with(|| (build(), tick, version));
                if entry.2 != version {
                    *entry = (build(), tick, version);
                }
                entry.1 = tick;
                if let Some(index) = &entry.0 {
                    let first = out.len();
                    index.query(lo, hi, out);
                    // A wall reaching over a tile border is in both tiles.
                    let mut k = first;
                    while k < out.len() {
                        if out[..first].iter().any(|o| o.id == out[k].id) {
                            out.swap_remove(k);
                        } else {
                            k += 1;
                        }
                    }
                }
            }
        }
    }

    /// Drops the tiles nobody used for [`WORLD_TILE_KEEP_S`] and the cells
    /// of trunks nobody used for [`WOOD_CELL_KEEP_S`].
    pub fn sweep(&mut self, tick: u64) {
        let keep = (WORLD_TILE_KEEP_S / SIM_DT) as u64;
        self.tiles
            .retain(|_, (_, used, _)| tick.saturating_sub(*used) <= keep);
        let keep = (WOOD_CELL_KEEP_S / SIM_DT) as u64;
        self.wood_cells
            .retain(|_, (_, used)| tick.saturating_sub(*used) <= keep);
        let cells = &self.wood_cells;
        self.wood_tiles
            .retain(|k, _| cells.keys().any(|c| c.tile == *k));
    }

    /// Tiles with an index in memory.
    pub fn loaded(&self) -> usize {
        self.tiles.len()
    }

    /// Resolves `body` (its road at height `y`) against the solids around
    /// it ([`resolve_static`]); off the road (`deep`) also against the
    /// trunks of the drawn trees ([`Self::trunks_near`]; none are made with
    /// collisions off). `scratch` is reused between calls.
    #[allow(clippy::too_many_arguments)]
    pub fn resolve(
        &mut self,
        body: &Body,
        y: f64,
        tick: u64,
        mode: Mode,
        max_heading: f64,
        deep: bool,
        scratch: &mut Vec<Solid>,
    ) -> Response {
        let reach = BODY_LENGTH_M / 2.0 + 0.5;
        scratch.clear();
        if mode == Mode::Off {
            return Response::default();
        }
        let (lo, hi) = (
            [body.pos[0] - reach, body.pos[1] - reach],
            [body.pos[0] + reach, body.pos[1] + reach],
        );
        self.solids_near(lo, hi, tick, scratch);
        if let Some(p) = &self.parked {
            p.solids(lo, hi, scratch);
        }
        self.closure_boards(lo, hi, scratch);
        if deep {
            self.trunks_near(lo, hi, tick, scratch);
        }
        // Railings and tunnel walls only at the height of the own road.
        scratch.retain(|s| s.reaches(y));
        resolve_static(body, scratch, mode, max_heading)
    }
}

/// A soft bump of a rider (12B), for the wobble and the sound.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bump {
    /// The server tick it happened at.
    pub tick: u64,
    /// Wobble strength (rad) and side (+1 = pushed to the right).
    pub strength: f64,
    pub side: f64,
}

/// Phase of a crash (12C), part of the rider state in snapshots.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CrashPhase {
    /// Going down (0.8 s): sliding to a stop, the ragdoll falls.
    Falling,
    /// Lying on the road (2–8 s by impact energy).
    Down,
    /// Picking the bike up and clipping in (1.5 s).
    Remount,
}

/// A crash as the clients see it (from the server, 12C, 12D: a crash is
/// only shown when the server says so).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CrashView {
    pub phase: CrashPhase,
    /// Since the crash began (s).
    pub elapsed_s: f64,
    /// Time down (s), by the impact energy.
    pub down_s: f64,
    pub kind: ContactKind,
    /// Who or what the rider hit.
    pub by: Option<RiderId>,
    /// The push at the contact in the rider's frame (m/s: along, right).
    pub impulse: [f64; 2],
    /// Speed when it happened (m/s).
    pub speed: f64,
}

impl CrashView {
    /// Seconds until the rider rides again.
    pub fn remaining_s(&self) -> f64 {
        (FALL_S + self.down_s + REMOUNT_S - self.elapsed_s).max(0.0)
    }

    /// Lying on the road (falling or down): the avatar is the ragdoll.
    pub fn on_the_ground(&self) -> bool {
        self.phase != CrashPhase::Remount
    }
}

/// The phase `elapsed_s` into a crash with `down_s` down; `None` once the
/// rider rides again.
pub fn crash_phase(elapsed_s: f64, down_s: f64) -> Option<CrashPhase> {
    if elapsed_s < FALL_S {
        Some(CrashPhase::Falling)
    } else if elapsed_s < FALL_S + down_s {
        Some(CrashPhase::Down)
    } else if elapsed_s < FALL_S + down_s + REMOUNT_S {
        Some(CrashPhase::Remount)
    } else {
        None
    }
}

/// The crash thresholds' factor on a road of `grip` (S6; 1 = dry): a
/// slippery road brings riders down at lower closing speeds – linear in
/// the grip (the sideways friction that catches a bike after a touch is
/// μ·g), never below [`MIN_CRASH_SCALE`]. Exactly 1 on a dry road.
pub fn crash_scale(grip: f64) -> f64 {
    if grip >= 1.0 {
        1.0
    } else {
        grip.max(MIN_CRASH_SCALE)
    }
}

/// The lowest [`crash_scale`] (sheet ice).
pub const MIN_CRASH_SCALE: f64 = 0.3;

/// Skids (spec §14 Phase 9 S6 → Phase 12): S6 caps a leaning rider's lean
/// at what the road's grip holds (`weather::lean_limit`). Asking for more –
/// a too-fast corner taken by leaning harder than the wet road allows –
/// makes the tyres slide: the excess lean builds up *slip* (this much
/// excess for a second = 1); while sliding the rider loses speed and the
/// bike wobbles once when the slide begins; at [`SKID_CRASH`] slip (and
/// [`SKID_CRASH_MPS`] or faster, in [`Mode::Full`]) the rider falls
/// ([`ContactKind::Slide`]). Leaning back within the grip recovers
/// ([`SKID_RECOVER_PER_S`]). Only on a road with less grip than dry
/// asphalt and with collisions on – a dry road, the weather physics off or
/// collisions off ride exactly as without skids. Autodrive never skids (it
/// is an aid, 12D: it never causes a crash by its own move; S6's slow-down
/// before sharp turns brakes for the grip).
pub const SKID_REF_RAD: f64 = 0.087;
/// Slip at which the rider falls.
pub const SKID_CRASH: f64 = 1.0;
/// Slip lost per second within the grip.
pub const SKID_RECOVER_PER_S: f64 = 2.0;
/// No skid below this speed (m/s): a foot comes down.
pub const SKID_MIN_MPS: f64 = 2.0;
/// No fall from a skid below this speed (m/s).
pub const SKID_CRASH_MPS: f64 = 3.0;
/// Deceleration while sliding at [`SKID_REF_RAD`] of excess or more (m/s²).
pub const SKID_DECEL_MPS2: f64 = 1.0;

/// A rider's skid state (server and the client's prediction).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Skid {
    pub slip: f64,
}

/// One tick of [`skid`].
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SkidStep {
    /// The speed lost this tick (m/s).
    pub speed_loss: f64,
    /// A slide began: the wobble (strength rad, side +1 = right).
    pub wobble: Option<(f64, f64)>,
    /// The rider falls (the hit for the crash sequence).
    pub crash: Option<Hit>,
}

/// One tick of a leaning rider's skid: `lean` is the lean asked for (rad,
/// positive = right; 0 for autodrive), `grip` the road's (S6), `speed`
/// after the physics step. See [`SKID_REF_RAD`].
pub fn skid(
    state: &mut Skid,
    lean: f64,
    grip: f64,
    speed: f64,
    mass: f64,
    mode: Mode,
    dt: f64,
) -> SkidStep {
    let mut out = SkidStep::default();
    if mode == Mode::Off || grip >= 1.0 {
        state.slip = 0.0;
        return out;
    }
    let asked = lean.abs().min(crate::physics::MAX_STEER_LEAN);
    let excess = asked - crate::weather::lean_limit(grip);
    if excess <= 0.0 || speed < SKID_MIN_MPS {
        state.slip = (state.slip - SKID_RECOVER_PER_S * dt).max(0.0);
        return out;
    }
    let share = (excess / SKID_REF_RAD).min(1.0);
    // The wheels slide out of the turn: to the left in a right-hand lean.
    let outward = -lean.signum();
    if state.slip == 0.0 {
        out.wobble = Some((wobble_strength(1.0 + 2.0 * share), outward));
    }
    state.slip += excess / SKID_REF_RAD * dt;
    out.speed_loss = (SKID_DECEL_MPS2 * share * dt).min(speed);
    if mode == Mode::Full && state.slip >= SKID_CRASH && speed >= SKID_CRASH_MPS {
        // A lowside: the bike slides out sideways (about 0.3 × the speed).
        let sideways = 0.3 * speed;
        out.crash = Some(Hit {
            kind: ContactKind::Slide,
            other: RiderId(0),
            closing_mps: sideways,
            energy_j: 0.5 * mass * sideways * sideways,
            impulse: [-0.1 * speed, outward * sideways],
        });
        state.slip = 0.0;
    }
    out
}

/// The lean a rider asks for, for [`skid`]: a leaning rider's (not
/// through a U-turn loop, where the rider is steered along the
/// centreline); 0 for autodrive.
pub fn skid_lean(
    steering: crate::physics::Steering,
    track: &dyn ocw_world::Track,
    distance: f64,
) -> f64 {
    match steering {
        crate::physics::Steering::Lean(l) if !track.assisted(distance) => l,
        _ => 0.0,
    }
}

/// A rider's lean in a steady curve (rad, as the avatar's).
pub fn lean_of(speed: f64, curvature: f64) -> f64 {
    (speed * speed * curvature / ocw_core::GRAVITY).atan()
}

#[cfg(test)]
mod props_tests;

#[cfg(test)]
mod woods_tests;

#[cfg(test)]
mod tests {
    use super::*;

    const M: f64 = 80.0;

    fn rider(id: u32, s: f64, d: f64, speed: f64) -> Body {
        Body::on_path(RiderId(id), s, d, 0.0, speed, M)
    }

    fn path() -> Frame {
        Frame::Path { loop_m: None }
    }

    /// Realism plan O11: the sweep across the world finds every close
    /// pair, in the order of the bodies, whichever way the riders lie.
    #[test]
    fn the_sweep_finds_the_pairs_of_all_against_all() {
        for (wide, deep) in [(60.0, 9.0), (9.0, 60.0), (25.0, 25.0), (0.0, 0.0)] {
            let bodies: Vec<Body> = (0..150u64)
                .map(|i| {
                    let r = splitmix(i);
                    let at = |shift: u32| ((r >> shift) % 1000) as f64 / 1000.0 - 0.5;
                    rider(i as u32, at(0) * wide, at(20) * deep, 8.0)
                })
                .collect();
            let mut all = Vec::new();
            for i in 0..bodies.len() {
                for j in i + 1..bodies.len() {
                    let d = delta(&bodies[i], &bodies[j], Frame::World);
                    if dot(d, d) < NEIGHBOUR_WINDOW_M * NEIGHBOUR_WINDOW_M {
                        all.push((i, j, d));
                    }
                }
            }
            assert!(all.len() > 100, "{}", all.len());
            assert_eq!(candidates(&bodies, Frame::World), all);
        }
    }

    #[test]
    fn footprints_overlap_in_the_path_frame() {
        let a = rider(1, 0.0, 0.0, 8.0);
        // Side by side 0.45 m apart: 5 cm overlap of the 0.5 m wide bodies.
        let b = rider(2, 0.0, 0.45, 8.0);
        let (n, depth) = overlap(&a, &b, sub(b.pos, a.pos)).unwrap();
        assert!((depth - 0.05).abs() < 1e-9, "{depth}");
        assert!((n[1] - 1.0).abs() < 1e-9, "normal to the right: {n:?}");
        // 0.55 m apart: no contact.
        let c = rider(3, 0.0, 0.55, 8.0);
        assert!(overlap(&a, &c, sub(c.pos, a.pos)).is_none());
        // Nose to tail 1.7 m apart: 5 cm along.
        let d = rider(4, 1.7, 0.0, 8.0);
        let (n, depth) = overlap(&a, &d, sub(d.pos, a.pos)).unwrap();
        assert!((depth - 0.05).abs() < 1e-9 && n[0] > 0.99, "{n:?} {depth}");
        // A rider turned by the heading reaches further sideways.
        let turned = Body {
            heading: 0.3,
            ..rider(5, 0.0, 0.6, 8.0)
        };
        assert!(overlap(&a, &turned, sub(turned.pos, a.pos)).is_some());
    }

    #[test]
    fn footprints_overlap_in_world_space() {
        // Two riders on crossing roads at a junction: one rides east, one
        // north; the second's nose reaches into the first's side.
        let east = Body {
            id: RiderId(1),
            pos: [100.0, 50.0],
            road: [1.0, 0.0],
            ..rider(1, 0.0, 0.0, 6.0)
        };
        let north = Body {
            id: RiderId(2),
            pos: [100.2, 49.0],
            road: [0.0, 1.0],
            ..rider(2, 0.0, 0.0, 6.0)
        };
        let all = [east, north];
        let found = detect(&all, Frame::World);
        assert_eq!(found.len(), 1, "{found:?}");
        // Far apart in different hash cells: nothing.
        let far = Body {
            pos: [200.0, 49.0],
            ..north
        };
        assert!(detect(&[east, far], Frame::World).is_empty());
    }

    #[test]
    fn contact_types() {
        let kind = |a: Body, b: Body| detect(&[a, b], path())[0];
        // Shoulder to shoulder.
        assert_eq!(
            kind(rider(1, 0.0, 0.0, 8.0), rider(2, 0.0, 0.45, 8.0)).kind,
            ContactKind::Side
        );
        // Front wheel squarely into the rear wheel ahead.
        let c = kind(rider(1, 0.0, 0.0, 9.0), rider(2, 1.7, 0.05, 7.0));
        assert_eq!(c.kind, ContactKind::RearEnd);
        assert_eq!(c.follower, Some(0));
        assert!((c.closing_mps - 2.0).abs() < 0.05, "{}", c.closing_mps);
        // Overlapping wheels from the side: a wheel touch, the rider
        // behind is the follower (in either order).
        let c = kind(rider(1, 1.55, 0.32, 7.0), rider(2, 0.0, 0.0, 8.0));
        assert_eq!(c.kind, ContactKind::WheelTouch);
        assert_eq!(c.follower, Some(1));
        // The front wheel beside the rear wheel ahead, touching: a wheel
        // touch too.
        let c = kind(rider(1, 0.0, 0.0, 8.0), rider(2, 1.3, 0.45, 8.0));
        assert_eq!(c.kind, ContactKind::WheelTouch);
        assert_eq!(c.follower, Some(0));
        // Opposite directions.
        let back = Body {
            heading: std::f64::consts::PI,
            ..rider(2, 1.6, 0.0, 5.0)
        };
        let c = kind(rider(1, 0.0, 0.0, 5.0), back);
        assert_eq!(c.kind, ContactKind::HeadOn);
        assert!((c.closing_mps - 10.0).abs() < 1e-6, "{}", c.closing_mps);
        // A fallen bike lying ahead.
        let fallen = Body {
            fallen: true,
            ..rider(2, 1.7, 0.0, 0.0)
        };
        let c = kind(rider(1, 0.0, 0.0, 6.0), fallen);
        assert_eq!(c.kind, ContactKind::Object);
        assert!((c.energy_j - 0.5 * M * 36.0).abs() < 1e-6);
    }

    #[test]
    fn soft_bump_separates_without_overlap_and_conserves_momentum() {
        // A rides into B from behind at 1.5 m/s more: below the threshold.
        let bodies = [rider(1, 0.0, 0.0, 9.0), rider(2, 1.65, 0.0, 7.5)];
        let r = resolve(&bodies, path(), Mode::Full, 10);
        assert!(r[0].crash.is_none() && r[1].crash.is_none());
        assert!(r[0].bump.is_some() && r[1].bump.is_some());
        // Pushed apart to touching: no overlap left.
        let moved: Vec<Body> = bodies
            .iter()
            .zip(&r)
            .map(|(b, r)| Body {
                pos: [b.pos[0] + r.ds, b.pos[1] + r.dd],
                speed: r.speed.unwrap_or(b.speed),
                ..*b
            })
            .collect();
        assert!(detect(&moved, path()).is_empty(), "no overlap left");
        // The faster rider slowed down, the slower one was pushed; the
        // momentum along the road is kept.
        let (va, vb) = (moved[0].speed, moved[1].speed);
        assert!(va < 9.0 && vb > 7.5, "{va} {vb}");
        let before = M * 9.0 + M * 7.5;
        let after = M * va + M * vb;
        assert!((before - after).abs() < 1e-6, "{before} {after}");
        // Almost fully inelastic: nearly the same speed afterwards.
        assert!((va - vb).abs() < 0.2, "{va} {vb}");
    }

    #[test]
    fn shoulder_rub_exchanges_speed_and_pushes_apart_sideways() {
        // B steers into A from the side while a little faster.
        let a = rider(1, 0.0, 0.0, 8.0);
        let b = Body {
            heading: -0.15,
            ..rider(2, 0.2, 0.46, 9.0)
        };
        let r = resolve(&[a, b], path(), Mode::Full, 1);
        assert!(r[0].crash.is_none() && r[1].crash.is_none(), "{r:?}");
        assert!(r[0].dd < 0.0 && r[1].dd > 0.0, "pushed apart: {r:?}");
        // The wobble is to the side each was pushed.
        assert!(r[0].bump.unwrap().1 < 0.0 && r[1].bump.unwrap().1 > 0.0);
        let (s, _) = r[0].bump.unwrap();
        assert!((WOBBLE_MIN_RAD..=WOBBLE_MAX_RAD).contains(&s));
        // B's heading into A is halved.
        assert!((r[1].heading.unwrap() + 0.075).abs() < 1e-9);
        // Friction: the faster slows, the slower speeds up.
        assert!(
            r[1].speed.unwrap() < 9.0 && r[0].speed.unwrap() > 8.0,
            "{r:?}"
        );
    }

    #[test]
    fn crash_at_and_above_the_threshold() {
        let manual = |b: Body| Body { manual: true, ..b };
        // Rear-end at 2.4 m/s more: a bump; at 2.5: the rider behind falls,
        // the one in front stays up.
        let r = resolve(
            &[manual(rider(1, 0.0, 0.0, 9.4)), rider(2, 1.7, 0.0, 7.0)],
            path(),
            Mode::Full,
            1,
        );
        assert!(r[0].crash.is_none(), "{r:?}");
        let r = resolve(
            &[manual(rider(1, 0.0, 0.0, 9.5)), rider(2, 1.7, 0.0, 7.0)],
            path(),
            Mode::Full,
            1,
        );
        let hit = r[0].crash.expect("the rider behind crashes");
        assert_eq!(hit.kind, ContactKind::RearEnd);
        assert_eq!(hit.other, RiderId(2));
        assert!(r[1].crash.is_none() && r[1].bump.is_some(), "{r:?}");
        // Hard enough, the rider in front goes down too.
        let r = resolve(
            &[manual(rider(1, 0.0, 0.0, 11.5)), rider(2, 1.7, 0.0, 7.0)],
            path(),
            Mode::Full,
            1,
        );
        assert!(r[0].crash.is_some() && r[1].crash.is_some());
        // Soft mode (group rides): never a crash.
        let r = resolve(
            &[manual(rider(1, 0.0, 0.0, 11.5)), rider(2, 1.7, 0.0, 7.0)],
            path(),
            Mode::Soft,
            1,
        );
        assert!(r.iter().all(|r| r.crash.is_none() && r.bump.is_some()));
        // A wheel touch at 1 m/s brings the follower down …
        let r = resolve(
            &[manual(rider(1, 0.0, 0.0, 8.0)), rider(2, 1.55, 0.32, 7.0)],
            path(),
            Mode::Full,
            1,
        );
        assert_eq!(r[0].crash.unwrap().kind, ContactKind::WheelTouch);
        assert!(
            r[1].crash.is_none(),
            "the rider hit in the rear wheel stays up"
        );
        // … and below it only when leaning into the other rider (hooking).
        let slow = manual(rider(1, 0.0, 0.0, 7.5));
        let r = resolve(&[slow, rider(2, 1.55, 0.32, 7.0)], path(), Mode::Full, 1);
        assert!(r[0].crash.is_none(), "{r:?}");
        let hooking = Body { lean: 0.2, ..slow };
        let r = resolve(&[hooking, rider(2, 1.55, 0.32, 7.0)], path(), Mode::Full, 1);
        assert!(r[0].crash.is_some(), "{r:?}");
        // Head-on above 1.5 m/s: both down.
        let back = Body {
            heading: std::f64::consts::PI,
            ..rider(2, 1.7, 0.0, 1.0)
        };
        let r = resolve(
            &[manual(rider(1, 0.0, 0.0, 1.0)), back],
            path(),
            Mode::Full,
            1,
        );
        assert!(r[0].crash.is_some() && r[1].crash.is_some());
        // A fallen bike hit at 3.5 m/s.
        let fallen = Body {
            fallen: true,
            ..rider(2, 1.7, 0.0, 0.0)
        };
        let r = resolve(&[rider(1, 0.0, 0.0, 3.4), fallen], path(), Mode::Full, 1);
        assert!(r[0].crash.is_none());
        let r = resolve(&[rider(1, 0.0, 0.0, 3.6), fallen], path(), Mode::Full, 1);
        assert_eq!(r[0].crash.unwrap().kind, ContactKind::Object);
    }

    #[test]
    fn two_autodrive_riders_only_bump() {
        // The same hard rear-end without a manual rider: bumps only.
        let r = resolve(
            &[rider(1, 0.0, 0.0, 11.5), rider(2, 1.7, 0.0, 7.0)],
            path(),
            Mode::Full,
            1,
        );
        assert!(r.iter().all(|r| r.crash.is_none() && r.bump.is_some()));
    }

    #[test]
    fn the_faller_is_deterministic() {
        // A hard side hit with equal pushes: the coin decides – the same
        // every time for the same tick and riders, and only one falls.
        let a = Body {
            heading: 0.2,
            manual: true,
            ..rider(1, 0.0, 0.0, 8.0)
        };
        let b = Body {
            heading: -0.2,
            ..rider(2, 0.0, 0.48, 8.0)
        };
        let first = resolve(&[a, b], path(), Mode::Full, 77);
        for _ in 0..5 {
            assert_eq!(resolve(&[a, b], path(), Mode::Full, 77), first);
        }
        let down: Vec<bool> = first.iter().map(|r| r.crash.is_some()).collect();
        assert_eq!(down.iter().filter(|d| **d).count(), 1, "{first:?}");
        assert_eq!(coin(77, a.id, b.id), down[0]);
        // The rider who steered into the other stays up when the pushes differ.
        let a_hard = Body {
            heading: 0.3,
            ..rider(1, 0.0, 0.0, 10.0)
        };
        let b_straight = Body {
            heading: 0.0,
            ..rider(2, 0.0, 0.48, 10.0)
        };
        let r = resolve(
            &[
                Body {
                    manual: true,
                    ..a_hard
                },
                b_straight,
            ],
            path(),
            Mode::Full,
            77,
        );
        assert!(r[0].crash.is_none() && r[1].crash.is_some(), "{r:?}");
    }

    #[test]
    fn a_fallen_bike_is_an_immovable_obstacle() {
        let fallen = Body {
            fallen: true,
            ..rider(2, 1.75, 0.3, 0.0)
        };
        // 1.8 × 1 m: reaches 0.8 m to the side – a rider 0.7 m beside its
        // centre still touches it.
        let beside = rider(3, 1.75, 1.0, 5.0);
        assert!(!detect(&[fallen, beside], path()).is_empty());
        let r = resolve(&[rider(1, 0.0, 0.0, 2.0), fallen], path(), Mode::Full, 1);
        assert_eq!(r[1], Response::default(), "the fallen bike does not move");
        assert!(r[0].ds < 0.0, "the rider is pushed back: {r:?}");
        assert!(r[0].speed.unwrap() < 0.5, "and stopped: {r:?}");
    }

    #[test]
    fn collisions_off_means_no_contact() {
        let bodies = [rider(1, 0.0, 0.0, 12.0), rider(2, 0.5, 0.1, 3.0)];
        let r = resolve(&bodies, path(), Mode::Off, 1);
        assert!(r.iter().all(|r| *r == Response::default()));
    }

    #[test]
    fn riders_a_lap_apart_meet_on_a_loop() {
        let bodies = [rider(1, 999.5, 0.0, 9.0), rider(2, 2001.1, 0.0, 7.0)];
        let found = detect(
            &bodies,
            Frame::Path {
                loop_m: Some(1000.0),
            },
        );
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].normal[0] > 0.99, "{found:?}");
    }

    #[test]
    fn crash_phases_and_time_down() {
        assert_eq!(down_s(0.0), DOWN_MIN_S);
        assert_eq!(down_s(1e9), DOWN_MAX_S);
        assert!(down_s(500.0) > down_s(100.0));
        let d = 3.0;
        assert_eq!(crash_phase(0.1, d), Some(CrashPhase::Falling));
        assert_eq!(crash_phase(FALL_S + 1.0, d), Some(CrashPhase::Down));
        assert_eq!(crash_phase(FALL_S + d + 0.1, d), Some(CrashPhase::Remount));
        assert_eq!(crash_phase(FALL_S + d + REMOUNT_S + 0.01, d), None);
    }

    #[test]
    fn the_wobble_fades_out() {
        assert_eq!(wobble(-0.1, 0.1, 1.0), 0.0);
        assert_eq!(wobble(WOBBLE_S, 0.1, 1.0), 0.0);
        let peak = (0..60)
            .map(|i| wobble(f64::from(i) * 0.01, 0.1, 1.0).abs())
            .fold(0.0, f64::max);
        assert!(peak > 0.04 && peak <= 0.1, "{peak}");
    }

    fn solid(shape: Shape, kind: ObstacleKind) -> Solid {
        Solid {
            shape,
            kind,
            y: None,
            id: 1,
        }
    }

    #[test]
    fn static_contacts_with_circles_and_walls() {
        let a = rider(1, 0.0, 0.0, 8.0);
        // A trunk just touching the front: normal forwards.
        let tree = solid(
            Shape::Circle {
                c: [1.0, 0.0],
                r: 0.3,
            },
            ObstacleKind::Tree,
        );
        let c = static_contact(&a, a.pos, a.velocity(), &tree).unwrap();
        assert!(
            (c.depth - 0.175).abs() < 1e-9 && c.normal[0] > 0.99,
            "{c:?}"
        );
        assert!((c.closing_mps - 8.0).abs() < 1e-9);
        // Beside it: none.
        let far = solid(
            Shape::Circle {
                c: [0.0, 0.6],
                r: 0.3,
            },
            ObstacleKind::Tree,
        );
        assert!(static_contact(&a, a.pos, a.velocity(), &far).is_none());
        // A wall along the rider's right side, overlapping 5 cm: normal to
        // the right, no closing speed (riding along it).
        let w = solid(
            Shape::Segment {
                a: [-5.0, 0.4],
                b: [5.0, 0.4],
                half: 0.2,
            },
            ObstacleKind::Wall,
        );
        let c = static_contact(&a, a.pos, a.velocity(), &w).unwrap();
        assert!((c.depth - 0.05).abs() < 1e-9 && c.normal[1] > 0.99, "{c:?}");
        assert_eq!(c.closing_mps, 0.0);
    }

    #[test]
    fn hitting_the_world_crashes_or_bumps_by_the_closing_speed() {
        let tree = solid(
            Shape::Circle {
                c: [0.95, 0.0],
                r: 0.3,
            },
            ObstacleKind::Tree,
        );
        let fast = rider(1, 0.0, 0.0, 8.0);
        let r = resolve_static(&fast, &[tree], Mode::Full, 1.2);
        let hit = r.crash.expect("8 m/s into a tree");
        assert_eq!(hit.kind, ContactKind::World(ObstacleKind::Tree));
        assert_eq!(hit.kind.label(), "tree");
        assert!((hit.energy_j - 0.5 * M * 64.0).abs() < 1e-6);
        // Pushed out, stopped.
        assert!(r.ds < 0.0 && r.speed == Some(0.0), "{r:?}");
        let moved = Body {
            pos: [fast.pos[0] + r.ds, fast.pos[1] + r.dd],
            ..fast
        };
        assert!(static_contact(&moved, moved.pos, [0.0, 0.0], &tree).is_none());
        // Soft bumps only: no crash; slowly (3 m/s): a bump.
        assert!(
            resolve_static(&fast, &[tree], Mode::Soft, 1.2)
                .crash
                .is_none()
        );
        let slow = rider(1, 0.0, 0.0, 3.0);
        let r = resolve_static(&slow, &[tree], Mode::Full, 1.2);
        assert!(r.crash.is_none() && r.bump.is_some());
        // Off: nothing.
        assert!(!resolve_static(&fast, &[tree], Mode::Off, 1.2).touched());
        // Glancing a wall at 15° (2.1 m/s into it): rides on along it.
        let wall = solid(
            Shape::Segment {
                a: [-5.0, 0.6],
                b: [5.0, 0.6],
                half: 0.2,
            },
            ObstacleKind::Wall,
        );
        let glance = Body {
            heading: 0.26,
            ..rider(1, 0.0, 0.25, 8.0)
        };
        let r = resolve_static(&glance, &[wall], Mode::Full, 1.2);
        assert!(r.crash.is_none() && r.bump.is_some(), "{r:?}");
        assert!(
            r.speed.unwrap() > 6.5 && r.heading.unwrap().abs() < 0.05,
            "{r:?}"
        );
        assert!(r.dd < 0.0, "pushed away from the wall");
    }

    #[test]
    fn the_road_edge_is_a_wall_above_30_degrees() {
        // Below 30°: the scrape (no hit).
        assert!(edge_hit(10.0, 0.5, M, 1.0, Mode::Full).is_none());
        // 40° at 10 m/s: 6.4 m/s into the edge, a crash.
        let r = edge_hit(10.0, 0.7, M, 1.0, Mode::Full).unwrap();
        let hit = r.crash.unwrap();
        assert_eq!(hit.kind, ContactKind::RoadEdge);
        assert!((hit.closing_mps - 10.0 * 0.7f64.sin()).abs() < 1e-9);
        assert_eq!(r.heading, Some(0.0));
        // Thrown back from the edge (to the left of a rider heading right).
        assert!(hit.impulse[1] < 0.0, "{hit:?}");
        // 40° at 4 m/s (2.6 m/s): a bump; soft bumps only: never a crash.
        let r = edge_hit(4.0, -0.7, M, 1.0, Mode::Full).unwrap();
        assert!(r.crash.is_none() && r.bump.unwrap().1 > 0.0);
        assert!(
            edge_hit(10.0, 0.7, M, 1.0, Mode::Soft)
                .unwrap()
                .crash
                .is_none()
        );
        assert!(edge_hit(10.0, 0.7, M, 1.0, Mode::Off).is_none());
    }

    /// S6's grip in the crash rules: a touch that is only a bump on a dry
    /// road brings a rider down on a wet one, and on ice much more easily;
    /// a dry road (grip 1) keeps the dry thresholds exactly.
    #[test]
    fn a_wet_road_brings_riders_down_more_easily() {
        let manual = |b: Body| Body { manual: true, ..b };
        let on = |g: f64, b: Body| Body { grip: g, ..b };
        // A rear-end at 2.0 m/s more: a bump when dry, a crash when wet.
        let pair = |g: f64, closing: f64| {
            resolve(
                &[
                    on(g, manual(rider(1, 0.0, 0.0, 7.0 + closing))),
                    on(g, rider(2, 1.7, 0.0, 7.0)),
                ],
                path(),
                Mode::Full,
                1,
            )
        };
        assert!(pair(1.0, 2.0)[0].crash.is_none());
        assert!(pair(0.75, 2.0)[0].crash.is_some(), "wet: down");
        // 1.2 m/s: a bump when wet, a crash on ice (0.4).
        assert!(pair(0.75, 1.2)[0].crash.is_none());
        assert!(pair(0.4, 1.2)[0].crash.is_some(), "ice: down");
        // The lowest closing speed that brings the rider down, by grip.
        let threshold = |g: f64| {
            (1..400)
                .map(|i| f64::from(i) * 0.01)
                .find(|v| pair(g, *v)[0].crash.is_some())
                .unwrap()
        };
        let (dry, wet, ice) = (threshold(1.0), threshold(0.75), threshold(0.4));
        assert!((dry - CRASH_RIDER_MPS).abs() < 0.06, "{dry}");
        assert!(wet < dry * 0.8 && ice < wet * 0.6, "{dry} {wet} {ice}");
        // A wheel touch at 0.8 m/s: up when dry, down when wet.
        let touch = |g: f64| {
            resolve(
                &[
                    on(g, manual(rider(1, 0.0, 0.0, 7.8))),
                    on(g, rider(2, 1.55, 0.32, 7.0)),
                ],
                path(),
                Mode::Full,
                1,
            )
        };
        assert!(touch(1.0)[0].crash.is_none());
        assert!(touch(0.75)[0].crash.is_some());
        // Soft bumps only (group rides) never crash, wet or not.
        let r = resolve(
            &[
                on(0.4, manual(rider(1, 0.0, 0.0, 10.0))),
                on(0.4, rider(2, 1.7, 0.0, 7.0)),
            ],
            path(),
            Mode::Soft,
            1,
        );
        assert!(r[0].crash.is_none() && r[1].crash.is_none());
        // Two autodrive riders still never bring each other down.
        let r = resolve(
            &[
                on(0.4, rider(1, 0.0, 0.0, 10.0)),
                on(0.4, rider(2, 1.7, 0.0, 7.0)),
            ],
            path(),
            Mode::Full,
            1,
        );
        assert!(r[0].crash.is_none() && r[1].crash.is_none());
        // The scale: exactly 1 when dry, linear below, never under the floor.
        assert_eq!(crash_scale(1.0), 1.0);
        assert_eq!(crash_scale(0.75), 0.75);
        assert_eq!(crash_scale(0.1), MIN_CRASH_SCALE);
    }

    #[test]
    fn a_wet_road_edge_and_world_hits_crash_earlier() {
        // 40° into the edge at 4.5 m/s (2.9 m/s into it): a bump when dry,
        // a crash when wet.
        assert!(
            edge_hit(4.5, 0.7, M, 1.0, Mode::Full)
                .unwrap()
                .crash
                .is_none()
        );
        assert!(
            edge_hit(4.5, 0.7, M, 0.75, Mode::Full)
                .unwrap()
                .crash
                .is_some()
        );
        // A post at 3 m/s: a bump when dry, a crash on ice.
        let post = Solid {
            id: 1,
            kind: ObstacleKind::Post,
            shape: Shape::Circle {
                c: [1.0, 0.0],
                r: 0.15,
            },
            y: None,
        };
        let body = |g: f64| Body {
            grip: g,
            manual: true,
            ..rider(1, 0.0, 0.0, 3.0)
        };
        let dry = resolve_static(&body(1.0), &[post], Mode::Full, 1.0);
        assert!(dry.crash.is_none() && dry.bump.is_some(), "{dry:?}");
        let icy = resolve_static(&body(0.4), &[post], Mode::Full, 1.0);
        assert_eq!(
            icy.crash.unwrap().kind,
            ContactKind::World(ObstacleKind::Post)
        );
        // The push is the same: only the threshold depends on the grip.
        assert_eq!((dry.ds, dry.dd, dry.speed), (icy.ds, icy.dd, icy.speed));
    }

    /// The skid (S6 grip → 12B): leaning further than the wet road holds
    /// slides, slows and wobbles, and held too long brings the rider down;
    /// within the grip, on a dry road, with collisions off or slowly,
    /// nothing happens.
    #[test]
    fn leaning_beyond_the_grip_skids_and_crashes() {
        let full = crate::physics::MAX_STEER_LEAN;
        let run = |lean: f64, grip: f64, speed: f64, mode: Mode, seconds: f64| {
            let mut s = Skid::default();
            let mut v = speed;
            let (mut lost, mut wobbles, mut crash, mut t) = (0.0, 0, None, 0.0);
            while t < seconds && crash.is_none() {
                let step = skid(&mut s, lean, grip, v, M, mode, SIM_DT);
                v -= step.speed_loss;
                lost += step.speed_loss;
                wobbles += usize::from(step.wobble.is_some());
                crash = step.crash.map(|h| (h, t));
                t += SIM_DT;
            }
            (lost, wobbles, crash, s)
        };
        // Wet (0.75): the cap is about 32°; leaning 40° skids.
        let cap = crate::weather::lean_limit(0.75);
        assert!(cap < full);
        let (lost, wobbles, crash, _) = run(full, 0.75, 10.0, Mode::Full, 3.0);
        let (hit, at) = crash.expect("down");
        assert_eq!(hit.kind, ContactKind::Slide);
        assert!(lost > 0.0 && wobbles == 1, "{lost} {wobbles}");
        assert!((0.3..1.5).contains(&at), "wet: down after {at} s");
        // The bike slides out of the turn (left in a right-hand lean).
        assert!(hit.impulse[1] < 0.0, "{hit:?}");
        // Ice (0.4): down much sooner.
        let (_, _, ice, _) = run(full, 0.4, 10.0, Mode::Full, 3.0);
        assert!(ice.unwrap().1 < at * 0.6, "{ice:?} vs {at}");
        // Within the grip: nothing; leaving the slip recovers.
        let (lost, wobbles, crash, s) = run(cap - 0.01, 0.75, 10.0, Mode::Full, 3.0);
        assert_eq!(
            (lost, wobbles, crash.is_none(), s.slip),
            (0.0, 0, true, 0.0)
        );
        let mut s = Skid { slip: 0.5 };
        skid(&mut s, 0.0, 0.75, 10.0, M, Mode::Full, 0.1);
        assert!((s.slip - 0.3).abs() < 1e-9);
        // Soft bumps only: it skids but never falls; slowly: no fall.
        let (lost, _, crash, _) = run(full, 0.4, 10.0, Mode::Soft, 3.0);
        assert!(lost > 0.0 && crash.is_none());
        let (_, _, crash, _) = run(full, 0.4, 2.5, Mode::Full, 3.0);
        assert!(
            crash.is_none(),
            "below {SKID_CRASH_MPS} m/s a foot comes down"
        );
        // A dry road and collisions off: exactly nothing.
        for (grip, mode) in [(1.0, Mode::Full), (0.4, Mode::Off)] {
            let (lost, wobbles, crash, s) = run(full, grip, 10.0, mode, 3.0);
            assert_eq!(
                (lost, wobbles, crash.is_none(), s.slip),
                (0.0, 0, true, 0.0)
            );
        }
    }

    #[test]
    fn a_hundred_riders_are_checked_quickly() {
        // A bunch of 100 on one route: 10 rows of 10 (§15: within 0.3 ms
        // per tick; release builds are much faster than this debug check).
        let bodies: Vec<Body> = (0..100)
            .map(|i| {
                rider(
                    i,
                    f64::from(i / 10) * 2.0,
                    f64::from(i % 10) * 0.55 - 2.5,
                    10.0,
                )
            })
            .collect();
        // And a crush: every rider touching its neighbours (0.45 m apart
        // sideways, 1.7 m along): about 180 contacts each tick.
        let crush: Vec<Body> = (0..100)
            .map(|i| {
                rider(
                    i,
                    f64::from(i / 10) * 1.7,
                    f64::from(i % 10) * 0.45 - 2.0,
                    10.0 - f64::from(i / 10) * 0.1,
                )
            })
            .collect();
        assert!(detect(&crush, path()).len() > 150);
        let budget = if cfg!(debug_assertions) { 3.0 } else { 0.3 };
        for (what, field) in [("a bunch", &bodies), ("a crush", &crush)] {
            let t = std::time::Instant::now();
            let n = 200;
            for tick in 0..n {
                let _ = resolve(field, path(), Mode::Full, tick);
            }
            let per_tick_ms = t.elapsed().as_secs_f64() * 1000.0 / n as f64;
            println!("collisions for 100 riders ({what}): {per_tick_ms:.4} ms per tick");
            assert!(per_tick_ms < budget, "{what}: {per_tick_ms} ms");
        }
    }
}
