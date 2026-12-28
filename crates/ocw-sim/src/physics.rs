//! Longitudinal bicycle physics along a 1D path (spec §5.1, §5.2).

use ocw_core::{AIR_DENSITY, GRAVITY, RiderProfile};

/// Fraction of pedal power that reaches the rear wheel on the default
/// road bike (each profile has its own, `RiderProfile::drivetrain_efficiency`).
pub const DRIVETRAIN_EFFICIENCY: f64 = 0.976;
/// Version of the physics model ([`resistance`], [`step`] and the constants
/// they use). Raise it with every change that moves a steady speed (the
/// golden table `tests/data/physics-reference.csv` then changes too); the
/// server sends it in `Welcome.physics_model`.
pub const MODEL_VERSION: u32 = 1;

/// The model version a `Welcome.physics_model` value means: 0 is a server
/// older than the field, which rode model 1.
pub fn model_of_wire(physics_model: u32) -> u32 {
    physics_model.max(1)
}

/// The note for a server that rides another physics model than this build
/// (`theirs` as sent in the Welcome); none when they agree.
pub fn model_differs_note(theirs: u32) -> Option<String> {
    let theirs = model_of_wire(theirs);
    (theirs != MODEL_VERSION).then(|| {
        format!(
            "physics differs: the server rides physics model {theirs}, this app {MODEL_VERSION} – speeds may be corrected; update to the server's version"
        )
    })
}

/// Extra mass equivalent of the rotating wheels, in kg.
pub const WHEEL_INERTIA_MASS_KG: f64 = 0.9;
/// Below this speed the propulsive force P/v is taken at the end of the
/// tick (implicitly, see [`step`]): finite from standstill, and a rider
/// with positive power always moves, crawling up even the steepest ramp.
/// With the brake key held it is taken as if riding at this speed, so the
/// brake holds a pedalling rider at standstill (as before).
pub const MIN_PROPULSION_SPEED: f64 = 1.0;
/// Fastest sideways movement when steering across the road, in m/s.
pub const MAX_LATERAL_SPEED: f64 = 1.5;
/// Distance kept from the road edge when steering, in metres.
pub const EDGE_MARGIN_M: f64 = ocw_world::riding_line::EDGE_MARGIN_M;

/// Largest lateral offset (either side) a rider may steer to on a road.
pub fn lateral_limit(road_width_m: f64) -> f64 {
    (road_width_m / 2.0 - EDGE_MARGIN_M).max(0.0)
}

/// How far across the road a rider may be: `half` metres either side of
/// `mid` (m right of the centreline; 0 on a road drawn whole).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lateral {
    pub mid: f64,
    pub half: f64,
}

impl From<f64> for Lateral {
    fn from(half: f64) -> Self {
        Self { mid: 0.0, half }
    }
}

impl Lateral {
    pub fn clamp(&self, lateral: f64) -> f64 {
        lateral.clamp(self.mid - self.half, self.mid + self.half)
    }

    /// Whether `lateral` is within it (`slack` m beyond allowed).
    pub fn holds(&self, lateral: f64, slack: f64) -> bool {
        (lateral - self.mid).abs() <= self.half + slack
    }
}

/// The lateral limit on the carriageway drawn at `distance` of `track`:
/// [`lateral_limit`] inside its edges, which stand off the walls beside it
/// (spec 4.8.6 *Rule: the wall stands beside the lower road*).
pub fn road_limit(track: &dyn ocw_world::Track, distance: f64) -> Lateral {
    let span = track.road_span_at(distance);
    Lateral {
        mid: span.mid(),
        half: lateral_limit(span.width()),
    }
}

/// Moves the lateral offset towards `target` by at most
/// `MAX_LATERAL_SPEED · dt` (steering is smooth, never a jump).
pub fn steer(current: f64, target: f64, dt: f64) -> f64 {
    let max = MAX_LATERAL_SPEED * dt;
    current + (target - current).clamp(-max, max)
}

/// How a rider steers (spec §6.1: intents, applied by the server and
/// predicted by the client with the same rule). Riders have a heading
/// relative to the road; the road's curves turn the road under them, so
/// keeping on it needs steering.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Steering {
    /// Autodrive: an autopilot leans the rider to hold a line, through
    /// curves. In a rider's controls (the server, the prediction, the
    /// intents) it is the offset from the riding line (m, positive =
    /// right; 0 = the line, spec 5.2.1 *Riding line*);
    /// [`crate::ride::tick_in`] adds the line, so [`apply_steering`] gets
    /// the lateral offset across the road (0 = the centreline).
    Auto(f64),
    /// Manual: lean by this angle (rad, positive = right) and ride the
    /// curve it gives, κ = g·tan(lean)/v². The road's own curves have to be
    /// steered, or the rider drifts to the edge.
    Lean(f64),
}

/// Largest lean a rider can steer with (rad, 40°; a dry road holds it,
/// tan 40° ≈ 0.84 of grip): at 60 km/h a curve of 33 m radius, at 70 km/h
/// 46 m (before 2026-11-28 30°: 49 m and 67 m, too wide to carve down a
/// descent in wild mode).
pub const MAX_STEER_LEAN: f64 = 0.70;
/// Tightest curve a rider steers by leaning, and the largest correction
/// the autopilot steers on top of the road's own curve (1/m, radius 5 m).
pub const MAX_TURN_CURVATURE: f64 = 0.2;
/// Largest angle between the rider and the road (rad, ~17°); in wild mode
/// riders may ride across the road ([`WILD_MAX_HEADING`]).
pub const MAX_HEADING: f64 = 0.3;
/// Largest angle to the road in wild mode (rad, ~83°): across the road
/// and away from it, never back along it (the band is a frame along the
/// road; a free ride leaves it for the terrain there, [`band_holds`]).
pub const WILD_MAX_HEADING: f64 = 1.45;
/// Largest angle to the road in wild mode on a road-graph path (rad, 90°,
/// spec 5.2.1 *Wild mode rides in any direction*): square across it; a
/// rider turning on beyond turns round – the path is rebuilt the other
/// way along the road ([`crate::wild::turn_round`]), so the route does not
/// bind a wild rider's direction. A plain route (no road graph) keeps
/// [`WILD_MAX_HEADING`].
pub const WILD_TURN_HEADING: f64 = std::f64::consts::FRAC_PI_2;
/// Wild mode's band frame: the share `1 − κ·y` of the road's length at a
/// rider `y` metres beside a curve is never taken below this (near the
/// curve's centre the frame no longer says where the rider is; a free
/// ride leaves the band for the terrain before, [`band_holds`]).
const BAND_MIN_SCALE: f64 = 0.2;
/// A free ride's wild rider leaves the band for the terrain where
/// `1 − κ·y` falls below this (more than half way to a curve's centre).
const BAND_LEAVE_SCALE: f64 = 0.5;

/// Wild mode's band (spec 5.2.1): how much of the road a rider `lateral`
/// metres beside it covers per metre of the road's centre line, `1 − κ·y`
/// (inside a curve less road is ridden around it, outside more).
pub fn band_scale(road_curvature: f64, lateral: f64) -> f64 {
    (1.0 - road_curvature * lateral).max(BAND_MIN_SCALE)
}

/// Wild mode: metres of road (its centre line) per metre ridden at
/// `heading` to it, `lateral` metres beside it, `cos(heading) / (1 − κ·y)`.
/// The road's gradient felt along the ride is its gradient times this
/// (riding across a descent is flat).
pub fn band_progress(heading: f64, road_curvature: f64, lateral: f64) -> f64 {
    heading.cos() / band_scale(road_curvature, lateral)
}

/// Whether the band frame still holds a wild rider (`lateral` m beside a
/// road of curvature `road_curvature`, at `heading` to it): not at its
/// edge riding outwards, not turned to its largest angle, not near a
/// curve's centre. A free ride's rider it no longer holds rides on into
/// the terrain in 2D (spec 14 Phase 13A, [`crate::offroad`]).
pub fn band_holds(lateral: f64, heading: f64, road_curvature: f64) -> bool {
    let at_edge = lateral.abs() >= WILD_LIMIT_M - 1e-6 && heading * lateral >= 0.0;
    let turned = heading.abs() >= WILD_MAX_HEADING * BAND_TURNED_SHARE;
    let near_centre = 1.0 - road_curvature * lateral < BAND_LEAVE_SCALE;
    !(at_edge || turned || near_centre)
}

/// Share of [`WILD_MAX_HEADING`] at which [`band_holds`] lets go.
const BAND_TURNED_SHARE: f64 = 0.97;
/// How far from the road riders in wild mode may go (m, either side).
pub const WILD_LIMIT_M: f64 = 60.0;
/// Up to this share of the largest angle to the road, turning is not
/// limited ([`apply_steering`]); above it, turning away from the road fades
/// out (autodrive stays below it).
const HEADING_KNEE: f64 = 0.7;
/// The same in wild mode: turning fades only from ~75° to the road, so a
/// wild rider goes where they lean almost up to the band's largest angle.
const WILD_HEADING_KNEE: f64 = 0.9;
/// Deceleration while pushing into the road edge (m/s²).
pub const EDGE_SCRUB_MPS2: f64 = 1.5;
/// Autodrive: largest angle it steers to the road (rad) and how quickly it
/// turns the rider to the heading it wants (s).
const AUTO_MAX_HEADING: f64 = 0.2;
const AUTO_TIME_S: f64 = 0.6;
/// Autodrive aims at the target this far ahead (s of riding, at least 4 m).
const AUTO_LOOKAHEAD_S: f64 = 1.5;

/// Applies `steering` for one tick: heading, lateral offset and progress
/// along the road, and the curvature ridden (`turn_curvature`, absolute).
/// `road_curvature` is the road's at the rider (1/m, positive = right),
/// `limit` how far across the road the rider may be ([`road_limit`], or
/// [`WILD_LIMIT_M`] either side in wild mode). Returns whether the rider scrapes along
/// the road edge (never in wild mode).
pub fn apply_steering(
    state: &mut RiderState,
    steering: Steering,
    road_curvature: f64,
    limit: impl Into<Lateral>,
    wild: bool,
    dt: f64,
) -> bool {
    steer_band(
        state,
        steering,
        road_curvature,
        limit.into(),
        wild,
        false,
        dt,
    )
}

/// [`apply_steering`] in wild mode on a track a rider may turn round on
/// (a road-graph path, [`ocw_world::Track::turns_round`]): the heading
/// turns freely up to [`WILD_TURN_HEADING`] (square across the road, no
/// fading before it), where [`crate::wild::turn_round`] takes over.
pub fn apply_wild_steering_round(
    state: &mut RiderState,
    steering: Steering,
    road_curvature: f64,
    dt: f64,
) -> bool {
    steer_band(
        state,
        steering,
        road_curvature,
        WILD_LIMIT_M.into(),
        true,
        true,
        dt,
    )
}

fn steer_band(
    state: &mut RiderState,
    steering: Steering,
    road_curvature: f64,
    limit: Lateral,
    wild: bool,
    round: bool,
    dt: f64,
) -> bool {
    let v = state.speed;
    let max_heading = match (wild, round) {
        (true, true) => WILD_TURN_HEADING,
        (true, false) => WILD_MAX_HEADING,
        (false, _) => MAX_HEADING,
    };
    let k = match steering {
        // Backing (spec 3.2 *Negative watts reverse*): the bike keeps its
        // heading to the road, autodrive and the lean do not steer.
        _ if v < 0.0 => road_curvature,
        Steering::Auto(target) => {
            let error = limit.clamp(target) - state.lateral_offset;
            let lookahead = (v * AUTO_LOOKAHEAD_S).max(4.0);
            let wanted = (error / lookahead)
                .atan()
                .clamp(-AUTO_MAX_HEADING, AUTO_MAX_HEADING);
            // The correction is limited, not the road's own curve: the
            // autopilot follows hairpins and the U-turn loop (§2.2.2).
            let correction = ((wanted - state.heading) / (AUTO_TIME_S * v.max(1.0)))
                .clamp(-MAX_TURN_CURVATURE, MAX_TURN_CURVATURE);
            road_curvature + correction
        }
        Steering::Lean(lean) if v > 0.1 => {
            (GRAVITY * lean.clamp(-MAX_STEER_LEAN, MAX_STEER_LEAN).tan() / (v * v))
                .clamp(-MAX_TURN_CURVATURE, MAX_TURN_CURVATURE)
        }
        Steering::Lean(_) => road_curvature,
    };
    let before = state.heading;
    // How fast the road turns under the rider (1/m ridden): its curvature
    // on the road; in wild mode only as fast as the rider gets along it –
    // a rider riding across the road, or far beside it, is not turned
    // with each of its bends (spec 5.2.1).
    let road_turn = if wild {
        road_curvature * band_progress(before, road_curvature, state.lateral_offset)
    } else {
        road_curvature
    };
    let mut turn = v * (k - road_turn) * dt;
    if turn * before > 0.0 && !round {
        // Turning further away from the road: the turn fades out towards
        // the largest angle, so the rider (and the avatar's lean) settles
        // there smoothly instead of stopping to turn from one tick to the
        // next.
        let knee = if wild {
            WILD_HEADING_KNEE
        } else {
            HEADING_KNEE
        };
        turn *= heading_room(before / max_heading, knee);
    }
    state.heading = (before + turn).clamp(-max_heading, max_heading);
    // The curvature actually ridden (for the lean of the avatar).
    state.turn_curvature = if v > 0.1 {
        road_turn + (state.heading - before) / (v * dt)
    } else {
        0.0
    };
    state.lateral_offset += v * state.heading.sin() * dt;
    // Riding at an angle to the road covers less of it (in wild mode also
    // less on the inside of a curve, more on the outside).
    let progress = if wild {
        band_progress(state.heading, road_curvature, state.lateral_offset)
    } else {
        state.heading.cos()
    };
    state.distance -= v * (1.0 - progress) * dt;
    let mut scraping = false;
    let across = state.lateral_offset - limit.mid;
    if across.abs() >= limit.half {
        // At the edge: along it, no further outwards.
        state.lateral_offset = limit.clamp(state.lateral_offset);
        if state.heading * across > 0.0 {
            state.heading = 0.0;
            // Along the edge, not leaning away from it (the turn was stopped).
            if v > 0.1 {
                state.turn_curvature = if wild {
                    road_curvature / band_scale(road_curvature, state.lateral_offset)
                } else {
                    road_curvature
                };
            }
            // Only pushing into the edge scrapes; rolling along it or
            // steering away from it does not.
            scraping = !wild;
        }
    }
    scraping
}

/// Share of a turn away from the road that still applies at `x` = heading
/// / largest heading: all of it up to `knee` ([`HEADING_KNEE`]), then less and less,
/// none at the largest angle.
fn heading_room(x: f64, knee: f64) -> f64 {
    let over = ((x.abs() - knee) / (1.0 - knee)).max(0.0);
    (1.0 - over * over).max(0.0)
}

/// State of one rider along their path.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct RiderState {
    /// Total distance ridden in metres (keeps growing over laps).
    pub distance: f64,
    /// Speed in m/s (never negative).
    pub speed: f64,
    /// Sideways offset from the road centerline in metres (positive = right).
    pub lateral_offset: f64,
    /// Direction of travel relative to the road in rad (positive = right).
    pub heading: f64,
    /// Curvature of the rider's own path in 1/m (positive = right): the
    /// road's plus the rider's steering; the avatar leans for it.
    pub turn_curvature: f64,
}

/// Conditions at the rider's position.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Environment {
    /// Gradient as rise over run.
    pub grade: f64,
    /// Headwind speed in m/s (negative = tailwind).
    pub headwind: f64,
    /// Air density in kg/m³.
    pub air_density: f64,
    /// Factor on the aerodynamic drag from drafting (1.0 = none, see `drafting`).
    pub drag_factor: f64,
    /// Braking deceleration in m/s² (0 = not braking).
    pub brake_mps2: f64,
    /// Factor on the road bike's rolling resistance from the surface
    /// (asphalt = 1); each profile feels its own share of it
    /// (`RiderProfile::surface_factor`).
    pub rolling_factor: f64,
    /// Extra shares of rolling resistance on top of the surface's, added
    /// up (each road effect adds its own: the road damage of spec Phase 8
    /// Q12, `crate::road_feel`; wet leaves …): the rolling resistance is
    /// `rolling_factor + surface_rolling · rolling_extra`
    /// ([`Environment::rolling`]): shares of the surface's own resistance,
    /// added to the weather's (whose factor wet leaves raise) – every road
    /// effect adds its share, none multiplies another's.
    pub rolling_extra: f64,
    /// The surface's own factor (asphalt 1, gravel 2.5, grass 6), before
    /// the weather: what the extras are shares of.
    pub surface_rolling: f64,
    /// The brake key is held: like a real brake it holds the rider at
    /// standstill against moderate pedalling (see [`step`]).
    pub brake_holds: bool,
}

/// Deceleration of the brake key: a firm stop (~3.5 s from 36 km/h).
/// Since the soft lock at 0 W (spec 3.2 *Soft lock at 0 W*, 2026-12-21)
/// the brake reaches it after [`BRAKE_SOFT_START_S`] and brakes harder
/// the longer it is held ([`brake_deceleration`]).
pub const BRAKE_DECELERATION_MPS2: f64 = 3.0;
/// The brake's gentle start (s): from half of
/// [`BRAKE_DECELERATION_MPS2`] to all of it.
pub const BRAKE_SOFT_START_S: f64 = 0.5;
/// How much harder the brake gets per second held after its start
/// (m/s² per s) …
pub const BRAKE_RAMP_MPS3: f64 = 1.0;
/// … up to this (m/s²): a hard stop on a dry road.
pub const BRAKE_MAX_MPS2: f64 = 5.0;

/// The brake key's deceleration (m/s²) after it has been on for `held_s`
/// seconds (spec 3.2 *Soft lock at 0 W*): a gentle start over the first
/// half second (1.5 → 3 m/s²), then harder the longer it is held (+1 m/s²
/// per second, at most [`BRAKE_MAX_MPS2`]).
pub fn brake_deceleration(held_s: f64) -> f64 {
    let t = held_s.max(0.0);
    if t < BRAKE_SOFT_START_S {
        BRAKE_DECELERATION_MPS2 * (0.5 + 0.5 * t / BRAKE_SOFT_START_S)
    } else {
        (BRAKE_DECELERATION_MPS2 + BRAKE_RAMP_MPS3 * (t - BRAKE_SOFT_START_S)).min(BRAKE_MAX_MPS2)
    }
}

impl Environment {
    /// Still air at sea level on the given gradient.
    pub fn with_grade(grade: f64) -> Self {
        Self {
            grade,
            headwind: 0.0,
            air_density: AIR_DENSITY,
            drag_factor: 1.0,
            brake_mps2: 0.0,
            rolling_factor: 1.0,
            rolling_extra: 0.0,
            surface_rolling: 1.0,
            brake_holds: false,
        }
    }

    /// The same environment with `extra` more rolling resistance (a share:
    /// 0.15 = 15 % more), added to the extras already there.
    pub fn with_rolling_extra(self, extra: f64) -> Self {
        Self {
            rolling_extra: self.rolling_extra + extra,
            ..self
        }
    }

    /// The factor on the road bike's rolling resistance: the surface's and
    /// the weather's, with the extras added.
    pub fn rolling(&self) -> f64 {
        self.rolling_factor + self.surface_rolling * self.rolling_extra.max(0.0)
    }

    /// The same environment on another surface.
    pub fn with_surface(self, surface: ocw_world::Surface) -> Self {
        Self {
            rolling_factor: surface.rolling_factor(),
            surface_rolling: surface.rolling_factor(),
            ..self
        }
    }

    /// The same environment with an extra deceleration (m/s², e.g. scraping
    /// along the road edge) on top of the brake.
    pub fn with_extra_deceleration(self, mps2: f64) -> Self {
        Self {
            brake_mps2: self.brake_mps2 + mps2,
            ..self
        }
    }

    /// The same environment, braking with the brake key on for `held_s`
    /// seconds ([`brake_deceleration`]) or not.
    pub fn with_brake_held(self, braking: bool, held_s: f64) -> Self {
        Self {
            brake_mps2: if braking {
                brake_deceleration(held_s)
            } else {
                0.0
            },
            brake_holds: braking,
            ..self
        }
    }

    /// The same environment, braking (`true`, at the full
    /// [`BRAKE_DECELERATION_MPS2`]) or not.
    pub fn with_brake(self, braking: bool) -> Self {
        Self {
            brake_mps2: if braking {
                BRAKE_DECELERATION_MPS2
            } else {
                0.0
            },
            brake_holds: braking,
            ..self
        }
    }

    /// The same environment in the weather (spec §14 Phase 9, S6): the
    /// wind against the rider (m/s, negative = tailwind), the air density
    /// (kg/m³) and a wet road's factor on the rolling resistance.
    pub fn in_weather(self, headwind: f64, air_density: f64, rolling_factor: f64) -> Self {
        Self {
            headwind,
            air_density,
            rolling_factor: self.rolling_factor * rolling_factor,
            ..self
        }
    }

    /// The same environment with a drafting drag factor.
    pub fn with_drag_factor(self, drag_factor: f64) -> Self {
        Self {
            drag_factor,
            ..self
        }
    }
}

/// Resistive forces in newtons at a given speed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Resistance {
    pub gravity: f64,
    pub rolling: f64,
    pub aero: f64,
}

impl Resistance {
    pub fn total(&self) -> f64 {
        self.gravity + self.rolling + self.aero
    }
}

/// Computes the resistive forces acting against the rider.
pub fn resistance(profile: &RiderProfile, env: &Environment, speed: f64) -> Resistance {
    let m = profile.total_mass_kg();
    let angle = env.grade.atan();
    let air = speed + env.headwind;
    Resistance {
        gravity: m * GRAVITY * angle.sin(),
        rolling: if speed > 0.0 {
            profile.crr * profile.surface_factor(env.rolling()) * m * GRAVITY * angle.cos()
        } else {
            0.0
        },
        aero: 0.5 * env.air_density * profile.cda_m2 * env.drag_factor * air * air.abs(),
    }
}

/// Advances `state` by `dt` seconds with `power_w` watts at the pedals.
///
/// Semi-implicit Euler; stable at the 50 Hz tick rate. Below
/// [`MIN_PROPULSION_SPEED`] the propulsive force P/v uses the speed at the
/// end of the tick (implicit in that term, the resistance explicit):
/// `m·(v₁ − v₀)/dt = P/v₁ − R`, a quadratic with exactly one positive root.
/// It is finite from standstill, unconditionally stable however small the
/// speed, and its fixed point is the exact steady speed P = R·v. So a rider
/// with positive power never stays at 0 km/h: on a ramp too steep for the
/// power they crawl at that steady speed (33 % at 200 W: ~2.6 km/h), and
/// they never roll backwards (speed is never negative; at 0 W they stop).
/// With the brake key held ([`Environment::brake_holds`]) the old floor
/// applies (the force as if riding at [`MIN_PROPULSION_SPEED`]), so the
/// brake still holds a pedalling rider at standstill. A negative power
/// (the power keys below 0 W, spec 3.2 *Negative watts reverse*) backs
/// the rider at walking pace instead (`reverse_step`): the only way the
/// speed goes below 0.
pub fn step(
    state: &mut RiderState,
    profile: &RiderProfile,
    power_w: f64,
    env: &Environment,
    dt: f64,
) {
    if power_w < 0.0 || state.speed < 0.0 {
        reverse_step(state, profile, power_w, env, dt);
        return;
    }
    let m = profile.total_mass_kg() + WHEEL_INERTIA_MASS_KG;
    let drive = profile.drivetrain_efficiency * power_w.max(0.0);
    let resist = resistance(profile, env, state.speed).total();
    let v0 = state.speed;
    state.speed = if v0 < MIN_PROPULSION_SPEED && drive > 0.0 && !env.brake_holds && dt > 0.0 {
        // m·v₁² − b·v₁ − drive·dt = 0 with b = m·v₀ − (R + m·a_brake)·dt.
        let b = m * v0 - (resist + m * env.brake_mps2) * dt;
        (b + (b * b + 4.0 * m * drive * dt).sqrt()) / (2.0 * m)
    } else {
        let accel = (drive / v0.max(MIN_PROPULSION_SPEED) - resist) / m;
        (v0 + (accel - env.brake_mps2) * dt).max(0.0)
    };
    state.distance += state.speed * dt;
}

/// The lowest power a rider may ask for (W): the power keys go below 0 W
/// down to this (spec 3.2 *Negative watts reverse*, v9.77) – a real
/// trainer's power is never negative, the keys' part makes the total so.
pub const MIN_POWER_W: f64 = -100.0;
/// The fastest a rider reverses (m/s): walking pace, 5 km/h.
pub const REVERSE_MAX_MPS: f64 = 5.0 / 3.6;
/// The negative power that reverses at [`REVERSE_MAX_MPS`] (W); less
/// negative power reverses proportionally slower (−50 W: 2.5 km/h).
pub const REVERSE_FULL_W: f64 = -MIN_POWER_W;
/// How fast the reverse speed is reached or left (m/s²): a rider walking
/// the bike back, never a jolt.
pub const REVERSE_ACCEL_MPS2: f64 = 1.0;
/// A rider still rolling forward with a negative power slows down at
/// this (m/s², on top of the resistance) before backing (a firm stop,
/// as the brake: the brake key's own deceleration).
pub const REVERSE_BRAKE_MPS2: f64 = BRAKE_DECELERATION_MPS2;

/// The reverse speed (m/s, ≤ 0) a power asks for: 0 for 0 W and more,
/// −[`REVERSE_MAX_MPS`] at [`MIN_POWER_W`] and below.
pub fn reverse_target(power_w: f64) -> f64 {
    if power_w >= 0.0 {
        return 0.0;
    }
    -REVERSE_MAX_MPS * (-power_w / REVERSE_FULL_W).min(1.0)
}

/// [`step`] with a negative power or while rolling backwards (spec 3.2
/// *Negative watts reverse*): not pedalling physics but a rider walking the
/// bike – still rolling forward it first stops ([`REVERSE_BRAKE_MPS2`]
/// on top of the resistance), then backs at the speed the power asks for
/// ([`reverse_target`], at most walking pace) whatever the gradient, and
/// back at 0 W or more (or with the brake held) it stops again; the
/// forward physics take over at standstill.
fn reverse_step(
    state: &mut RiderState,
    profile: &RiderProfile,
    power_w: f64,
    env: &Environment,
    dt: f64,
) {
    let v0 = state.speed;
    state.speed = if v0 > 0.0 {
        let m = profile.total_mass_kg() + WHEEL_INERTIA_MASS_KG;
        let resist = resistance(profile, env, v0).total().max(0.0);
        (v0 - (resist / m + REVERSE_BRAKE_MPS2 + env.brake_mps2) * dt).max(0.0)
    } else {
        let target = if env.brake_holds {
            0.0
        } else {
            reverse_target(power_w)
        };
        let dv = REVERSE_ACCEL_MPS2 * dt;
        if v0 < target {
            (v0 + dv).min(target)
        } else {
            (v0 - dv).max(target)
        }
    };
    state.distance += state.speed * dt;
}

/// Power in watts needed to hold `speed` steadily under `env`.
pub fn steady_state_power(profile: &RiderProfile, env: &Environment, speed: f64) -> f64 {
    resistance(profile, env, speed).total() * speed / profile.drivetrain_efficiency
}

/// Steady speed (m/s) at which `power_w` holds under `env` (bisection of
/// [`steady_state_power`] to well below 1 µm/s).
pub fn steady_speed(profile: &RiderProfile, env: &Environment, power_w: f64) -> f64 {
    let (mut lo, mut hi) = (0.0, 40.0);
    for _ in 0..80 {
        let v = 0.5 * (lo + hi);
        if steady_state_power(profile, env, v) > power_w {
            hi = v;
        } else {
            lo = v;
        }
    }
    lo
}

#[cfg(test)]
mod tests {
    use super::*;

    fn riding(speed: f64) -> RiderState {
        RiderState {
            speed,
            ..Default::default()
        }
    }

    #[test]
    fn leaning_rides_a_curve_and_the_road_does_not_steer() {
        // Straight road, 10 m/s, leaning 10° right: κ = g·tan(10°)/v².
        let mut s = riding(10.0);
        let lean = 10f64.to_radians();
        apply_steering(&mut s, Steering::Lean(lean), 0.0, 3.0, false, 0.02);
        assert!((s.turn_curvature - GRAVITY * lean.tan() / 100.0).abs() < 1e-6);
        for _ in 0..25 {
            apply_steering(&mut s, Steering::Lean(lean), 0.0, 3.0, false, 0.02);
        }
        assert!(s.heading > 0.05 && s.lateral_offset > 0.0, "{s:?}");
        // Upright on a road curving left: the rider keeps going straight,
        // so relative to the road they drift right until the edge.
        let mut s = riding(10.0);
        let mut scraped = false;
        for _ in 0..500 {
            scraped |= apply_steering(&mut s, Steering::Lean(0.0), -0.02, 3.0, false, 0.02);
        }
        assert_eq!(s.lateral_offset, 3.0);
        assert!(scraped);
        // Leaning just right for the curve keeps the line.
        let mut s = riding(10.0);
        let follow = (100.0 * -0.02 / GRAVITY).atan();
        for _ in 0..500 {
            assert!(!apply_steering(
                &mut s,
                Steering::Lean(follow),
                -0.02,
                3.0,
                false,
                0.02
            ));
        }
        assert!(
            s.lateral_offset.abs() < 1e-6 && s.heading.abs() < 1e-9,
            "{s:?}"
        );
        assert!((s.turn_curvature + 0.02).abs() < 1e-9);
    }

    /// Regression: once at the edge, the rider scraped (and was braked) on
    /// every tick, even riding straight along it or steering away.
    #[test]
    fn only_pushing_into_the_edge_scrapes() {
        let at_edge = || RiderState {
            speed: 8.0,
            lateral_offset: 3.0,
            ..Default::default()
        };
        // Rolling along the edge, upright on a straight road.
        let mut s = at_edge();
        for _ in 0..100 {
            assert!(!apply_steering(
                &mut s,
                Steering::Lean(0.0),
                0.0,
                3.0,
                false,
                0.02
            ));
        }
        assert_eq!(s.lateral_offset, 3.0);
        // Autodrive with its line at the edge.
        let mut s = at_edge();
        for _ in 0..100 {
            assert!(!apply_steering(
                &mut s,
                Steering::Auto(3.0),
                0.0,
                3.0,
                false,
                0.02
            ));
        }
        // Leaning into it scrapes; the other edge too.
        let mut s = at_edge();
        assert!(apply_steering(
            &mut s,
            Steering::Lean(0.3),
            0.0,
            3.0,
            false,
            0.02
        ));
        assert_eq!((s.lateral_offset, s.heading), (3.0, 0.0));
        let mut s = RiderState {
            lateral_offset: -3.0,
            ..at_edge()
        };
        assert!(apply_steering(
            &mut s,
            Steering::Lean(-0.3),
            0.0,
            3.0,
            false,
            0.02
        ));
        // A bend that turns the road away under an upright rider pushes too.
        let mut s = at_edge();
        assert!(apply_steering(
            &mut s,
            Steering::Lean(0.0),
            -0.02,
            3.0,
            false,
            0.02
        ));
        // Steering away leaves the edge without scraping.
        let mut s = at_edge();
        for _ in 0..50 {
            assert!(!apply_steering(
                &mut s,
                Steering::Lean(-0.3),
                0.0,
                3.0,
                false,
                0.02
            ));
        }
        assert!(s.lateral_offset < 2.5, "{s:?}");
    }

    /// Regression: the ridden curvature (the avatar's lean) jumped to the
    /// road's when the heading hit its limit, and to the other side when
    /// the edge stopped the rider.
    #[test]
    fn the_lean_settles_smoothly_at_the_largest_angle_and_the_edge() {
        for (limit, wild) in [(1000.0, false), (2.9, false), (WILD_LIMIT_M, true)] {
            let max_heading = if wild { WILD_MAX_HEADING } else { MAX_HEADING };
            let mut s = riding(10.0);
            let lean = Steering::Lean(MAX_STEER_LEAN);
            apply_steering(&mut s, lean, 0.0, limit, wild, 0.02);
            let full = s.turn_curvature;
            assert!(full > 0.05, "{s:?}");
            let mut last = full;
            for _ in 0..1000 {
                apply_steering(&mut s, lean, 0.0, limit, wild, 0.02);
                assert!(s.heading <= max_heading, "{s:?}");
                assert!(s.turn_curvature >= 0.0, "{limit}: {s:?}");
                // At most a fifth of the full curve per tick (the 40° lean
                // fades within ~0.16 of it at 17°; the bug was a jump of all).
                assert!(
                    (s.turn_curvature - last).abs() < 0.2 * full,
                    "{limit}: jumps from {last} to {s:?}"
                );
                last = s.turn_curvature;
            }
            // It turned as far as it may (or got stopped by the edge).
            if limit > 100.0 {
                assert!(s.heading > 0.97 * max_heading, "{s:?}");
            } else {
                assert_eq!(s.lateral_offset, limit, "{s:?}");
            }
        }
    }

    #[test]
    fn autodrive_holds_its_line_through_curves() {
        let mut s = riding(12.0);
        s.lateral_offset = 2.0;
        let mut worst: f64 = 0.0;
        for i in 0..1500 {
            // Left, straight, then right curves.
            let k = [-0.03, 0.0, 0.025][i / 500];
            apply_steering(&mut s, Steering::Auto(0.0), k, 3.0, false, 0.02);
            if i > 300 {
                worst = worst.max(s.lateral_offset.abs());
            }
        }
        // It got to the middle and stays there through the curves.
        assert!(worst < 0.2, "worst {worst}");
        assert!((s.turn_curvature - 0.025).abs() < 0.002, "{s:?}");
    }

    #[test]
    fn wild_riders_leave_the_road() {
        let mut s = riding(8.0);
        let mut scraped = false;
        for _ in 0..1500 {
            scraped |= apply_steering(&mut s, Steering::Lean(0.3), 0.0, WILD_LIMIT_M, true, 0.02);
            assert!(s.heading <= WILD_MAX_HEADING);
        }
        assert!(!scraped);
        assert_eq!(s.lateral_offset, WILD_LIMIT_M);
        // Riding at an angle covers less road.
        assert!(s.distance < 0.0);
    }

    #[test]
    fn surfaces_and_the_edge_slow_the_rider() {
        let profile = RiderProfile::default();
        let speed_after = |env: Environment| {
            let mut s = riding(10.0);
            for _ in 0..500 {
                step(&mut s, &profile, 150.0, &env, 0.02);
            }
            s.speed
        };
        let flat = Environment::with_grade(0.0);
        let asphalt = speed_after(flat);
        let gravel = speed_after(flat.with_surface(ocw_world::Surface::Gravel));
        let grass = speed_after(flat.with_surface(ocw_world::Surface::Grass));
        let edge = speed_after(flat.with_extra_deceleration(EDGE_SCRUB_MPS2));
        assert!(
            asphalt > gravel + 0.3 && gravel > grass + 0.3,
            "{asphalt} {gravel} {grass}"
        );
        assert!(edge < asphalt - 2.0, "{edge}");
    }
    use ocw_core::SIM_DT;

    fn ride(power: f64, grade: f64, seconds: f64) -> RiderState {
        let profile = RiderProfile::default();
        let env = Environment::with_grade(grade);
        let mut s = RiderState::default();
        for _ in 0..(seconds / SIM_DT) as usize {
            step(&mut s, &profile, power, &env, SIM_DT);
        }
        s
    }

    #[test]
    fn flat_200w_reaches_realistic_speed() {
        let s = ride(200.0, 0.0, 120.0);
        let kmh = s.speed * 3.6;
        assert!((32.0..36.0).contains(&kmh), "{kmh} km/h");
        // Steady state: power balance holds.
        let p = steady_state_power(
            &RiderProfile::default(),
            &Environment::with_grade(0.0),
            s.speed,
        );
        assert!((p - 200.0).abs() < 1.0, "{p} W");
    }

    #[test]
    fn climbing_is_slower() {
        let flat = ride(250.0, 0.0, 120.0).speed;
        let climb = ride(250.0, 0.06, 120.0).speed;
        assert!(climb < flat * 0.6, "flat {flat}, climb {climb}");
        // 250 W on 6 % for an 83 kg system is about 13–15 km/h.
        assert!(
            (12.0..16.0).contains(&(climb * 3.6)),
            "{} km/h",
            climb * 3.6
        );
    }

    #[test]
    fn coasting_downhill_accelerates_and_uphill_stops() {
        assert!(ride(0.0, -0.05, 30.0).speed > 10.0);
        let mut s = RiderState {
            speed: 5.0,
            ..Default::default()
        };
        let profile = RiderProfile::default();
        let env = Environment::with_grade(0.08);
        for _ in 0..500 {
            step(&mut s, &profile, 0.0, &env, SIM_DT);
        }
        assert_eq!(s.speed, 0.0, "never rolls backwards");
    }

    #[test]
    fn starts_from_standstill() {
        assert!(ride(150.0, 0.0, 5.0).speed > 3.0);
    }

    /// Regression (free ride, Liechtenstein): at 200 W on a 33 % ramp the
    /// rider stalled at exactly 0 km/h for ever, because the drive force
    /// from standstill was floored at 1 m/s (195 N < 270 N of gravity).
    /// Now they start, crawl up at the analytic steady speed and keep going.
    #[test]
    fn starts_and_crawls_up_a_33_percent_ramp_at_200w() {
        let profile = RiderProfile::default();
        let env = Environment::with_grade(0.33);
        // Analytic: 0.976 · 200 W = v · (m g sin θ + Crr m g cos θ + ½ ρ CdA v²).
        let m = profile.total_mass_kg();
        let theta = 0.33f64.atan();
        let resist = m * GRAVITY * (theta.sin() + profile.crr * theta.cos());
        let analytic = profile.drivetrain_efficiency * 200.0 / resist;
        assert!((0.6..0.8).contains(&analytic), "{analytic} m/s");
        let mut s = RiderState::default();
        let mut last = 0.0;
        for i in 0..(60.0 / SIM_DT) as usize {
            step(&mut s, &profile, 200.0, &env, SIM_DT);
            assert!(
                s.speed > 0.0 && s.distance > last,
                "stuck at tick {i}: {s:?}"
            );
            last = s.distance;
        }
        // Equilibrium: the analytic speed (aero is negligible at ~2.6 km/h).
        assert!(
            (s.speed - analytic).abs() < 0.01 * analytic,
            "{} vs {analytic} m/s",
            s.speed
        );
        assert!(
            (s.speed - steady_speed(&profile, &env, 200.0)).abs() < 1e-3,
            "{s:?}"
        );
        assert!(s.distance > 0.95 * analytic * 60.0, "{s:?}");
        // From standstill, stopped on the ramp (e.g. after a U-turn) too.
        let mut s = RiderState::default();
        step(&mut s, &profile, 200.0, &env, SIM_DT);
        assert!(s.speed > 0.05, "{s:?}");
    }

    /// Positive power never leaves a rider at 0 km/h, however steep and
    /// weak; nobody rolls backwards; the low-speed solve is stable (no
    /// oscillation around the crawl speed).
    #[test]
    fn positive_power_always_moves_forwards() {
        let profile = RiderProfile::default();
        for (grade, power) in [(0.5, 50.0), (1.0, 20.0), (0.33, 200.0), (0.15, 5.0)] {
            let env = Environment::with_grade(grade);
            let mut s = RiderState::default();
            let mut speeds = Vec::new();
            for _ in 0..(30.0 / SIM_DT) as usize {
                step(&mut s, &profile, power, &env, SIM_DT);
                assert!(s.speed > 0.0, "{grade}, {power} W: {s:?}");
                speeds.push(s.speed);
            }
            let tail = &speeds[speeds.len() - 100..];
            let (lo, hi) = tail
                .iter()
                .fold((f64::MAX, 0.0f64), |(a, b), &v| (a.min(v), b.max(v)));
            assert!(hi - lo < 1e-6 + 1e-3 * hi, "{grade}, {power} W: {lo}..{hi}");
        }
    }

    /// The brake key still holds a rider pedalling moderately at standstill.
    #[test]
    fn the_brake_holds_a_pedalling_rider() {
        let profile = RiderProfile::default();
        let env = Environment::with_grade(0.0).with_brake(true);
        let mut s = RiderState::default();
        for _ in 0..100 {
            step(&mut s, &profile, 200.0, &env, SIM_DT);
        }
        assert_eq!((s.speed, s.distance), (0.0, 0.0));
    }

    #[test]
    fn drafting_is_faster_at_the_same_power() {
        let profile = RiderProfile::default();
        let speed_after = |factor: f64| {
            let mut s = RiderState::default();
            let env = Environment::with_grade(0.0).with_drag_factor(factor);
            for _ in 0..(120 * 50) {
                step(&mut s, &profile, 200.0, &env, SIM_DT);
            }
            s.speed
        };
        let (alone, drafting) = (speed_after(1.0), speed_after(0.7));
        assert!(drafting > alone * 1.08, "{alone} vs {drafting}");
    }

    #[test]
    fn steering_is_rate_limited_and_reaches_the_target() {
        assert_eq!(lateral_limit(7.0), 2.9);
        assert_eq!(lateral_limit(1.0), 0.0);
        let mut x = 0.0;
        for _ in 0..50 {
            x = steer(x, 2.0, SIM_DT); // 1 s
        }
        assert!((x - 1.5).abs() < 1e-9, "{x}");
        for _ in 0..50 {
            x = steer(x, 2.0, SIM_DT);
        }
        assert_eq!(x, 2.0);
        assert_eq!(steer(2.0, -1.0, 0.0), 2.0);
    }

    #[test]
    fn braking_stops_the_rider() {
        let profile = RiderProfile::default();
        let mut s = RiderState {
            speed: 10.0,
            ..Default::default()
        };
        let env = Environment::with_grade(0.0).with_brake(true);
        let mut t = 0.0;
        while s.speed > 0.0 && t < 10.0 {
            step(&mut s, &profile, 0.0, &env, SIM_DT);
            t += SIM_DT;
        }
        assert!((2.5..3.5).contains(&t), "stopped after {t} s");
        // Stays stopped, never rolls backwards.
        step(&mut s, &profile, 0.0, &env, SIM_DT);
        assert_eq!(s.speed, 0.0);
        assert_eq!(
            Environment::with_grade(0.0).with_brake(false).brake_mps2,
            0.0
        );
    }

    /// Spec 3.2 *Soft lock at 0 W* (2026-12-21): the brake key starts
    /// gently (half of the firm 3 m/s² at first, all of it after half a
    /// second) and brakes harder the longer it is held, up to 5 m/s².
    #[test]
    fn the_brake_starts_gently_and_gets_harder_while_held() {
        assert_eq!(brake_deceleration(0.0), 1.5);
        assert!((brake_deceleration(0.25) - 2.25).abs() < 1e-12);
        assert_eq!(
            brake_deceleration(BRAKE_SOFT_START_S),
            BRAKE_DECELERATION_MPS2
        );
        assert_eq!(brake_deceleration(1.5), 4.0);
        assert_eq!(brake_deceleration(10.0), BRAKE_MAX_MPS2);
        let mut last = 0.0;
        for i in 0..200 {
            let d = brake_deceleration(f64::from(i) * SIM_DT);
            assert!(d >= last, "never softer while held");
            last = d;
        }
        // Held from 36 km/h it stops in about 3 s, and stays stopped.
        let profile = RiderProfile::default();
        let mut s = RiderState {
            speed: 10.0,
            ..Default::default()
        };
        let mut t = 0.0;
        while s.speed > 0.0 && t < 10.0 {
            let env = Environment::with_grade(0.0).with_brake_held(true, t);
            step(&mut s, &profile, 0.0, &env, SIM_DT);
            t += SIM_DT;
        }
        assert!((2.2..3.6).contains(&t), "stopped after {t} s");
        let env = Environment::with_grade(0.0).with_brake_held(true, t);
        step(&mut s, &profile, 0.0, &env, SIM_DT);
        assert_eq!(s.speed, 0.0);
        assert_eq!(
            Environment::with_grade(0.0)
                .with_brake_held(false, 3.0)
                .brake_mps2,
            0.0
        );
    }

    /// Each profile's steady speed at 250 W relative to the road bike's.
    fn relative_speeds(env: Environment) -> Vec<(ocw_core::ProfileId, f64)> {
        let road = steady_speed(&RiderProfile::default(), &env, 250.0);
        ocw_core::ProfileId::ALL
            .into_iter()
            .map(|id| {
                let p = RiderProfile::curated(id, 75.0);
                (id, steady_speed(&p, &env, 250.0) / road - 1.0)
            })
            .collect()
    }

    fn of(v: &[(ocw_core::ProfileId, f64)], id: ocw_core::ProfileId) -> f64 {
        v.iter().find(|p| p.0 == id).expect("listed").1
    }

    /// Spec §2.5: at 250 W on flat asphalt every curated profile is within
    /// ±3 % of the road bike's speed; on a 6 % climb within ±5 %.
    #[test]
    fn profile_differences_are_capped() {
        use ocw_core::ProfileId::*;
        for (env, cap) in [
            (Environment::with_grade(0.0), 0.03),
            (Environment::with_grade(0.06), 0.05),
        ] {
            for (id, d) in relative_speeds(env) {
                assert!(d.abs() <= cap, "{id:?} at grade {}: {d:+.4}", env.grade);
            }
        }
        // The profiles do differ: aero is faster on the flat, climbing
        // faster uphill.
        let flat = relative_speeds(Environment::with_grade(0.0));
        let climb = relative_speeds(Environment::with_grade(0.06));
        assert!(of(&flat, RoadAero) > 0.005 && of(&flat, TimeTrial) > of(&flat, RoadAero));
        assert!(of(&climb, RoadClimbing) > 0.005 && of(&flat, RoadClimbing) < 0.0);
        assert!(of(&flat, Mountain) < of(&flat, Gravel) && of(&flat, Gravel) < 0.0);
        // The folding bike (upright, small wheels) is the slowest within
        // the caps, on the flat and uphill (spec 2.5, 2026-11-28).
        for v in [&flat, &climb] {
            assert!(
                v.iter()
                    .all(|(id, d)| *id == Folding || *d > of(v, Folding))
            );
        }
    }

    /// The folding bike's numbers for the spec (run with `--nocapture`):
    /// its speed at 150 and 250 W on the flat and on a 6 % climb against
    /// the road bike's, for a 75 kg rider.
    #[test]
    fn folding_bike_speeds() {
        use ocw_core::ProfileId::*;
        for power in [150.0, 250.0] {
            for grade in [0.0, 0.06] {
                let env = Environment::with_grade(grade);
                let road = steady_speed(&RiderProfile::default(), &env, power);
                let fold = steady_speed(&RiderProfile::curated(Folding, 75.0), &env, power);
                println!(
                    "folding {power} W {:.0} %: {:.2} km/h, road {:.2} km/h ({:+.2} %)",
                    grade * 100.0,
                    fold * 3.6,
                    road * 3.6,
                    (fold / road - 1.0) * 100.0
                );
                assert!(fold < road);
                // The caps hold at 250 W (spec 2.5); at 150 W, where the
                // rolling resistance counts more, it is a little further
                // behind.
                let cap = if grade > 0.0 { 0.05 } else { 0.03 };
                let cap = if power < 200.0 { cap + 0.01 } else { cap };
                assert!(fold / road > 1.0 - cap);
            }
        }
        // Small wheels feel gravel more than the road bike's.
        let gravel = Environment::with_grade(0.0).with_surface(ocw_world::Surface::Gravel);
        assert!(of(&relative_speeds(gravel), Folding) < 0.0);
    }

    /// Surface-dependent rolling resistance (spec §5.2.1): wide tyres feel
    /// less of gravel and grass, so off the asphalt gravel and mountain
    /// bikes are faster than the road bike, the TT bike slower on grass.
    #[test]
    fn wide_tyres_pay_off_off_road() {
        use ocw_core::ProfileId::*;
        let on = |s| Environment::with_grade(0.0).with_surface(s);
        let gravel = relative_speeds(on(ocw_world::Surface::Gravel));
        let grass = relative_speeds(on(ocw_world::Surface::Grass));
        assert!(of(&gravel, Gravel) > 0.01, "{gravel:?}");
        assert!(of(&gravel, Mountain) > 0.01, "{gravel:?}");
        assert!(of(&grass, Mountain) > of(&grass, Gravel), "{grass:?}");
        assert!(of(&grass, Gravel) > 0.05, "{grass:?}");
        assert!(of(&grass, TimeTrial) < 0.0, "{grass:?}");
        for id in ocw_core::ProfileId::ALL {
            assert_eq!(RiderProfile::curated(id, 70.0).surface_factor(1.0), 1.0);
        }
    }

    /// Negative watts reverse (spec 3.2, v9.77): a rider rolling forward
    /// stops first, then backs at walking pace, capped at 5 km/h however
    /// negative the power and whatever the gradient; back at 0 W the rider
    /// stops and pedals forward again from standstill.
    #[test]
    fn negative_power_reverses_at_walking_pace() {
        let p = RiderProfile::default();
        let flat = Environment::with_grade(0.0);
        let mut s = RiderState {
            speed: 8.0,
            distance: 100.0,
            ..Default::default()
        };
        // Rolling at 29 km/h: stops within a few seconds, never jumps back.
        let mut t = 0.0;
        while s.speed > 0.0 {
            let before = s.speed;
            step(&mut s, &p, -100.0, &flat, SIM_DT);
            assert!(s.speed < before && s.speed >= 0.0);
            t += SIM_DT;
            assert!(t < 4.0, "{s:?}");
        }
        let stopped_at = s.distance;
        // Backing: the speed goes to −5 km/h and no further, the distance
        // goes back.
        for _ in 0..500 {
            step(&mut s, &p, -400.0, &flat, SIM_DT);
            assert!(s.speed >= -REVERSE_MAX_MPS - 1e-12, "{s:?}");
        }
        assert!((s.speed + REVERSE_MAX_MPS).abs() < 1e-9, "{s:?}");
        assert!(s.distance < stopped_at - 5.0, "{s:?}");
        // Half the power: half the speed; uphill or downhill the same.
        for grade in [-0.15, 0.0, 0.2] {
            let env = Environment::with_grade(grade);
            for _ in 0..300 {
                step(&mut s, &p, -50.0, &env, SIM_DT);
            }
            assert!(
                (s.speed + REVERSE_MAX_MPS / 2.0).abs() < 1e-9,
                "{grade} {s:?}"
            );
        }
        // The brake holds a backing rider too.
        for _ in 0..100 {
            step(&mut s, &p, -100.0, &flat.with_brake(true), SIM_DT);
        }
        assert_eq!(s.speed, 0.0);
        // 0 W: stops, then pedalling rides forward as before.
        s.speed = -1.0;
        for _ in 0..100 {
            step(&mut s, &p, 0.0, &flat, SIM_DT);
        }
        assert_eq!(s.speed, 0.0);
        for _ in 0..100 {
            step(&mut s, &p, 200.0, &flat, SIM_DT);
        }
        assert!(s.speed > 1.0, "{s:?}");
        assert_eq!(reverse_target(0.0), 0.0);
        assert_eq!(reverse_target(-1000.0), -REVERSE_MAX_MPS);
    }
}
