//! Build physics: parts within the curated profiles (spec §14 Phase 4,
//! 4G; §2.5). Pure, shared by the server (the truth, §6.1), the client's
//! prediction and the workshop's effect lines.
//!
//! The frameset decides the profile ([`ProfileId`]); the other parts carry
//! real weights and a few curated **class steps** – `rolling` (tyres; each
//! step ±[`ROLLING_STEP`] of the profile's Crr, negative = rolls better),
//! `aero` (wheels, cockpits, frames, bags; each step ∓[`AERO_STEP_M2`] of
//! CdA, positive = less drag) and `efficiency` (groupsets; each step
//! ±[`EFFICIENCY_STEP`] of drivetrain efficiency). The client sends only
//! part ids; the values come from the server's copy of the catalogue
//! ([`PartTable`], `assets/parts.toml`).
//!
//! [`build`] adds them up – bike mass = profile mass + Σ (part − base
//! part), at least [`min_bike_mass_kg`] – and then **caps each kind
//! separately** (Phase 4 Q27 (b)): rolling (Crr), aero (CdA), weight (mass)
//! and drivetrain (efficiency) each may make the bike at most its own
//! share ([`Kind::budget`]) of [`FLAT_CAP`] faster or slower than the
//! profile's base build on flat asphalt and of [`CLIMB_CAP`] on a
//! [`CLIMB_GRADE`] climb, at each of the [`REFERENCE_POWERS_W`]
//! ([`REFERENCE_RIDER_KG`]). A kind beyond its share keeps the largest
//! part of its change that fits; the shares add up to the caps, so the
//! whole build stays within them. Since each kind is one value held on
//! its own, a better part never lowers what the other parts give.
//!
//! Race modes ([`PhysicsMode`]): *Open* (parts count, within the caps),
//! *Profile* (only the frame's profile counts; the default for races and
//! group rides) and *Equal* (one profile for everyone).
//!
//! **Kit (spec §14 Phase 4, 4C, v3.04):** the rider's apparel items (the
//! slots of [`KIT_SLOTS`]) are catalogue parts too: real weights (added to
//! the system mass after the bike's mass floor), finer `aero` steps
//! ([`KIT_AERO_STEP_M2`]: TT helmet, skinsuit, aero jersey / bibs,
//! overshoes, aero socks) and a tiny `efficiency` step
//! ([`KIT_EFFICIENCY_STEP`]: stiff race shoes); comfort items have none.
//! An item may `cover` other kit slots (a skinsuit covers the bib shorts:
//! those then do not count). Bike and kit share the **same caps**, so
//! buying kit can never break the fairness limit; like parts, kit counts
//! only in *Open*.
//!
//! **Speed (v3.05):** aero items change only CdA, so their effect grows
//! with speed (watts ∝ v³); the caps hold at each of the
//! [`REFERENCE_POWERS_W`], and the cards show a [`Benefit`]: watts saved
//! at [`SCORE_SPEEDS_KMH`] on the flat and the speed gain at the reference
//! rider on the flat and at 6 %.

use std::sync::OnceLock;

use ocw_core::{BikeType, ProfileId, RiderProfile};
use serde::Deserialize;

use crate::event::EventKind;
use crate::physics::{Environment, steady_speed, steady_state_power};

/// Rolling resistance per `rolling` class step (share of the profile's Crr).
pub const ROLLING_STEP: f64 = 0.04;
/// Drag area per `aero` class step (m²; a positive class has less drag).
pub const AERO_STEP_M2: f64 = 0.004;
/// Drivetrain efficiency per `efficiency` class step (absolute share).
pub const EFFICIENCY_STEP: f64 = 0.003;
/// Class ranges per part: `rolling` and `aero` −2 … +2, `efficiency` −1 … +1.
pub const CLASS_RANGE: i32 = 2;
pub const EFFICIENCY_RANGE: i32 = 1;
/// Drag area per `aero` step of a kit item (m²): finer than a bike part's,
/// so a TT helmet (+4) and a skinsuit (+2) together are worth about a
/// third of the flat cap (≈ +0.5 % at the reference ride, spec 4C).
pub const KIT_AERO_STEP_M2: f64 = 0.0008;
/// Drivetrain efficiency per `efficiency` step of a kit item (stiff race
/// shoes: a tiny step).
pub const KIT_EFFICIENCY_STEP: f64 = 0.001;
/// Kit `aero` range: −4 … +4.
pub const KIT_AERO_RANGE: i32 = 4;
/// The rider's kit slots (spec §14 Phase 4, 4C): apparel catalogue parts.
/// Body, skin, face and hair are free choices of the look and never change
/// the physics; nor do the glasses (looks only, weight not counted).
pub const KIT_SLOTS: [&str; 9] = [
    "jersey", "shorts", "socks", "shoes", "gloves", "helmet", "cap", "glasses", "lens",
];
/// The kit slots whose real weights count (spec 4C: light shoes, light
/// helmets); clothing, gloves, caps, glasses and lenses are comfort items without effect.
pub const KIT_WEIGHT_SLOTS: [&str; 2] = ["shoes", "helmet"];

/// Largest speed difference of a build against its profile on flat asphalt
/// at the reference ride (spec 4G, Q2: +1.5 %).
pub const FLAT_CAP: f64 = 0.015;
/// The same on a [`CLIMB_GRADE`] climb (+2.5 %).
pub const CLIMB_CAP: f64 = 0.025;
/// The reference ride of the caps: power and rider weight (as for the
/// profile caps of §2.5).
pub const REFERENCE_POWER_W: f64 = 250.0;
pub const REFERENCE_RIDER_KG: f64 = 75.0;
/// The caps hold at each of these powers (spec 4G, v3.05: aero builds
/// are bounded by the flat cap at every speed, weight builds by the climb
/// cap).
pub const REFERENCE_POWERS_W: [f64; 3] = [150.0, 250.0, 400.0];

/// The kinds of a build that the caps hold apart (spec 4G *Caps*, Phase 4
/// Q27 (b)): each moves one value of the physics, and each is held within
/// its own share of [`FLAT_CAP`] / [`CLIMB_CAP`] ([`Kind::budget`]), so a
/// better part of one kind never lowers what the other kinds give.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// Rolling resistance (Crr): the tyres.
    Rolling,
    /// Drag area (CdA): frames, wheels, cockpits, bags and aero kit.
    Aero,
    /// The mass of bike and kit.
    Weight,
    /// Drivetrain efficiency: groupsets and stiff race shoes.
    Drivetrain,
}

impl Kind {
    pub const ALL: [Kind; 4] = [Kind::Rolling, Kind::Aero, Kind::Weight, Kind::Drivetrain];

    pub fn id(self) -> &'static str {
        match self {
            Kind::Rolling => "rolling",
            Kind::Aero => "aero",
            Kind::Weight => "weight",
            Kind::Drivetrain => "drivetrain",
        }
    }

    /// The kind's share of the caps: the largest speed difference (flat,
    /// climb) that this kind alone may make against the profile, at each
    /// of the [`REFERENCE_POWERS_W`] (75 kg, steady state). The shares add
    /// up to [`FLAT_CAP`] and [`CLIMB_CAP`], so the whole build stays
    /// within the old limit. Taken from the catalogue (spec 4G *Caps*):
    /// the kinds that only one slot moves – rolling (the tyres) and the
    /// drivetrain (groupset and race shoes) – get all that the catalogue's
    /// best gives on any profile at any reference power (race tyres
    /// +0.59 % / +0.47 % at 150 W, top groupset with race shoes +0.16 % /
    /// +0.39 %), so they are never cut; the kinds that stack over many
    /// slots – aero (frame, wheels, cockpit, kit) and weight (every part)
    /// – share the rest, aero the flat and weight the climb.
    pub fn budget(self) -> (f64, f64) {
        match self {
            Kind::Rolling => (0.0060, 0.0047),
            Kind::Aero => (0.0060, 0.0020),
            Kind::Weight => (0.0013, 0.0143),
            Kind::Drivetrain => (0.0017, 0.0040),
        }
    }

    fn index(self) -> usize {
        self as usize
    }

    /// `base` with this kind's value taken from `from`.
    pub fn with(self, base: &BuildParams, from: &BuildParams) -> BuildParams {
        let mut p = *base;
        match self {
            Kind::Rolling => p.crr = from.crr,
            Kind::Aero => p.cda_m2 = from.cda_m2,
            Kind::Weight => p.bike_mass_kg = from.bike_mass_kg,
            Kind::Drivetrain => p.drivetrain_efficiency = from.drivetrain_efficiency,
        }
        p
    }
}

/// The speeds of the watts-saved scores (km/h, flat).
pub const SCORE_SPEEDS_KMH: [f64; 3] = [25.0, 35.0, 45.0];
/// Aero items "pay off above" this speed (km/h; spec 4G: noticeable from
/// 25–30 km/h, significant from 35–40).
pub const AERO_PAYS_OFF_KMH: f64 = 30.0;
/// The climb of the climbing cap.
pub const CLIMB_GRADE: f64 = 0.06;
/// Lightest bike (kg): the UCI limit for road, TT and gravel bikes.
pub const MIN_BIKE_MASS_KG: f64 = 6.8;
/// Lightest mountain bike (kg).
pub const MIN_MTB_MASS_KG: f64 = 9.0;
/// The profile everyone rides in *Equal* mode.
pub const EQUAL_PROFILE: ProfileId = ProfileId::Road;

/// The mass floor of a bike type (spec 4G).
pub fn min_bike_mass_kg(bike: BikeType) -> f64 {
    match bike {
        // The folding bike's steel frame, fenders and rack: no lighter
        // than a mountain bike either.
        BikeType::Mountain | BikeType::Folding => MIN_MTB_MASS_KG,
        _ => MIN_BIKE_MASS_KG,
    }
}

/// Whose physics count in a race (spec §2.5 *Race modes*, 4G).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PhysicsMode {
    /// The profile and the parts (within the caps): free ride, single
    /// player, workouts, time trials.
    #[default]
    Open,
    /// Only the frame's profile; the parts are cosmetic. The default for
    /// races and group rides.
    Profile,
    /// One profile ([`EQUAL_PROFILE`]) for everyone; bikes and parts are
    /// only shown.
    Equal,
}

impl PhysicsMode {
    pub const ALL: [PhysicsMode; 3] = [Self::Open, Self::Profile, Self::Equal];

    /// Id in commands and files.
    pub fn id(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Profile => "profile",
            Self::Equal => "equal",
        }
    }

    /// Name for the event panel and the cards.
    pub fn name(self) -> &'static str {
        match self {
            Self::Open => "Open",
            Self::Profile => "Profile",
            Self::Equal => "Equal",
        }
    }

    /// What it means, in a few words.
    pub fn describe(self) -> &'static str {
        match self {
            Self::Open => "parts count (within the caps)",
            Self::Profile => "only the frame's profile counts, parts are cosmetic",
            Self::Equal => "everyone rides the same bike physics",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|m| m.id().eq_ignore_ascii_case(s.trim()))
    }

    /// The mode of an event whose organiser chose none: *Profile* for
    /// races and group rides, *Open* for a time trial against the own
    /// ghost (spec 4G).
    pub fn for_event(kind: &EventKind) -> Self {
        match kind {
            EventKind::TimeTrial { .. } => Self::Open,
            EventKind::Race { .. } | EventKind::GroupRide { .. } => Self::Profile,
        }
    }
}

/// The physics of one catalogue part (the server's copy of
/// `assets/parts.toml`; names and prices are the workshop's).
#[derive(Debug, Clone, PartialEq)]
pub struct PartPhysics {
    pub id: String,
    pub slot: String,
    /// A free stock part (tier `base`).
    pub base: bool,
    pub weight_g: u32,
    pub fits: Vec<BikeType>,
    /// Frames: the physics profile.
    pub profile: Option<ProfileId>,
    /// Class steps, clamped to [`CLASS_RANGE`] / [`EFFICIENCY_RANGE`]
    /// (kit: aero to [`KIT_AERO_RANGE`]).
    pub rolling: i32,
    pub aero: i32,
    pub efficiency: i32,
    /// Kit slots this item covers (a skinsuit: the bib shorts).
    pub covers: Vec<String>,
}

/// Whether `slot` is one of the rider's kit slots ([`KIT_SLOTS`]).
pub fn is_kit_slot(slot: &str) -> bool {
    KIT_SLOTS.contains(&slot)
}

impl PartPhysics {
    /// An apparel item of the rider's kit (not a bike part).
    pub fn is_kit(&self) -> bool {
        is_kit_slot(&self.slot)
    }

    /// Whether the part can be on a bike of `profile`: its bike type, and
    /// a frameset only on its own profile.
    pub fn fits(&self, profile: ProfileId) -> bool {
        self.fits.contains(&profile.bike())
            && (self.slot != "frame" || self.profile == Some(profile))
    }
}

#[derive(Deserialize)]
struct RawPart {
    id: String,
    slot: String,
    tier: String,
    weight_g: u32,
    fits: Vec<String>,
    profile: Option<String>,
    #[serde(default)]
    rolling: i32,
    #[serde(default)]
    aero: i32,
    #[serde(default)]
    efficiency: i32,
    #[serde(default)]
    covers: Vec<String>,
}

#[derive(Deserialize)]
struct RawTable {
    #[serde(default)]
    part: Vec<RawPart>,
}

/// The parts' physics, as the server knows them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PartTable {
    parts: Vec<PartPhysics>,
}

/// The shipped catalogue (the same file the workshop reads).
pub const SHIPPED_PARTS: &str = include_str!("../../../assets/parts.toml");

impl PartTable {
    /// Reads the physics keys of `assets/parts.toml` (the other keys are
    /// the workshop's and are skipped here).
    pub fn parse(text: &str) -> Result<Self, String> {
        let raw: RawTable = toml::from_str(text).map_err(|e| format!("parts: {e}"))?;
        let mut parts = Vec::with_capacity(raw.part.len());
        for r in raw.part {
            let fits = r
                .fits
                .iter()
                .map(|f| BikeType::parse(f).ok_or_else(|| format!("{}: bike type {f:?}", r.id)))
                .collect::<Result<Vec<_>, _>>()?;
            let profile = match r.profile.as_deref() {
                None => None,
                Some(p) => {
                    Some(ProfileId::parse(p).ok_or_else(|| format!("{}: profile {p:?}", r.id))?)
                }
            };
            let aero_range = if is_kit_slot(&r.slot) {
                KIT_AERO_RANGE
            } else {
                CLASS_RANGE
            };
            parts.push(PartPhysics {
                base: r.tier == "base",
                weight_g: r.weight_g,
                fits,
                profile,
                rolling: r.rolling.clamp(-CLASS_RANGE, CLASS_RANGE),
                aero: r.aero.clamp(-aero_range, aero_range),
                efficiency: r.efficiency.clamp(-EFFICIENCY_RANGE, EFFICIENCY_RANGE),
                covers: r.covers,
                slot: r.slot,
                id: r.id,
            });
        }
        Ok(Self { parts })
    }

    /// The shipped table (parsed once).
    pub fn shipped() -> &'static PartTable {
        static T: OnceLock<PartTable> = OnceLock::new();
        T.get_or_init(|| {
            PartTable::parse(SHIPPED_PARTS).unwrap_or_else(|e| panic!("shipped parts.toml: {e}"))
        })
    }

    pub fn parts(&self) -> &[PartPhysics] {
        &self.parts
    }

    pub fn get(&self, id: &str) -> Option<&PartPhysics> {
        self.parts.iter().find(|p| p.id == id)
    }

    /// The base part of `slot` on a bike of `profile` (frames: the
    /// profile's base frameset).
    pub fn base(&self, slot: &str, profile: ProfileId) -> Option<&PartPhysics> {
        self.parts
            .iter()
            .find(|p| p.base && p.slot == slot && p.fits(profile))
    }

    /// The slots, in catalogue order.
    fn slots(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for p in &self.parts {
            if !out.contains(&p.slot.as_str()) {
                out.push(&p.slot);
            }
        }
        out
    }

    /// The parts that count of `parts` on a bike of `profile`: known, not
    /// a base part, fitting, the first of each slot; in slot order. Unknown,
    /// unfitting and (with accounts) not owned parts count as the base part.
    pub fn fitted(&self, profile: ProfileId, parts: &[String]) -> Vec<&PartPhysics> {
        let mut by_slot: Vec<&PartPhysics> = Vec::new();
        for id in parts {
            let Some(p) = self.get(id) else { continue };
            if p.base || !p.fits(profile) || by_slot.iter().any(|q| q.slot == p.slot) {
                continue;
            }
            by_slot.push(p);
        }
        // A kit item covering other slots (a skinsuit): those do not count.
        let covered: Vec<String> = by_slot.iter().flat_map(|p| p.covers.clone()).collect();
        by_slot.retain(|p| !covered.contains(&p.slot));
        let order = self.slots();
        by_slot.sort_by_key(|p| order.iter().position(|s| *s == p.slot));
        by_slot
    }
}

/// The values of a build that the physics uses.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BuildParams {
    pub bike_mass_kg: f64,
    pub cda_m2: f64,
    pub crr: f64,
    pub drivetrain_efficiency: f64,
}

impl BuildParams {
    /// The profile's own values (the stock bike).
    pub fn of(profile: ProfileId) -> Self {
        let p = profile.profile();
        Self {
            bike_mass_kg: p.bike_mass_kg,
            cda_m2: p.cda_m2,
            crr: p.crr,
            drivetrain_efficiency: p.drivetrain_efficiency,
        }
    }

    /// `self` moved `t` of the way to `to`.
    pub fn lerp(&self, to: &Self, t: f64) -> Self {
        let l = |a: f64, b: f64| a + (b - a) * t;
        Self {
            bike_mass_kg: l(self.bike_mass_kg, to.bike_mass_kg),
            cda_m2: l(self.cda_m2, to.cda_m2),
            crr: l(self.crr, to.crr),
            drivetrain_efficiency: l(self.drivetrain_efficiency, to.drivetrain_efficiency),
        }
    }

    /// The rider profile of these values for a rider of `weight_kg`.
    pub fn rider_profile(&self, profile: ProfileId, weight_kg: f64) -> RiderProfile {
        RiderProfile {
            bike_mass_kg: self.bike_mass_kg,
            cda_m2: self.cda_m2,
            crr: self.crr,
            drivetrain_efficiency: self.drivetrain_efficiency,
            ..RiderProfile::curated(profile, weight_kg)
        }
    }
}

/// A bike's build: the profile plus the fitted parts, capped.
#[derive(Debug, Clone, PartialEq)]
pub struct Build {
    pub profile: ProfileId,
    /// The fitted (non-base) part ids that count, in slot order.
    pub parts: Vec<String>,
    /// The sum of the parts before the caps (mass floor applied).
    pub raw: BuildParams,
    /// What the physics uses.
    pub params: BuildParams,
    /// The mass floor held the bike up.
    pub mass_floored: bool,
    /// The kit's weight against the base kit (kg; in `bike_mass_kg`,
    /// after the floor).
    pub kit_mass_kg: f64,
    /// Share of each kind's raw change that is kept (1 = within its
    /// budget), by [`Kind::ALL`]'s order.
    pub kept: [f64; 4],
    /// Speed against the profile's base build at the reference ride, on
    /// the flat and on the climb (0.012 = 1.2 % faster), after the caps.
    pub flat_gain: f64,
    pub climb_gain: f64,
}

impl Build {
    /// The profile's base build (no parts).
    pub fn stock(profile: ProfileId) -> Self {
        let p = BuildParams::of(profile);
        Self {
            profile,
            parts: Vec::new(),
            raw: p,
            params: p,
            mass_floored: false,
            kit_mass_kg: 0.0,
            kept: [1.0; 4],
            flat_gain: 0.0,
            climb_gain: 0.0,
        }
    }

    /// Whether the caps cut the build back (any kind).
    pub fn capped(&self) -> bool {
        Kind::ALL.iter().any(|k| self.kind_capped(*k))
    }

    /// The share of `kind`'s raw change that is kept (1 = within its
    /// budget).
    pub fn kept(&self, kind: Kind) -> f64 {
        self.kept[kind.index()]
    }

    /// Whether the caps cut `kind` back.
    pub fn kind_capped(&self, kind: Kind) -> bool {
        self.kept(kind) < 1.0 - 1e-9
    }

    pub fn is_stock(&self) -> bool {
        self.parts.is_empty()
    }

    /// The rider profile of this build for a rider of `weight_kg`.
    pub fn rider_profile(&self, weight_kg: f64) -> RiderProfile {
        self.params.rider_profile(self.profile, weight_kg)
    }

    /// The build's hash ([`build_hash`]).
    pub fn hash(&self) -> u32 {
        build_hash(self.profile, &self.parts)
    }

    /// The effect of going from `from` to this build.
    pub fn effect_from(&self, from: &Build) -> Effect {
        Effect {
            flat: self.flat_gain - from.flat_gain,
            climb: self.climb_gain - from.climb_gain,
            mass_kg: self.params.bike_mass_kg - from.params.bike_mass_kg,
            capped: self.capped(),
        }
    }
}

/// A compact hash of a build for the snapshots (0 = the profile's stock
/// bike): FNV-1a of the profile id and the fitted part ids.
pub fn build_hash(profile: ProfileId, parts: &[String]) -> u32 {
    if parts.is_empty() {
        return 0;
    }
    let mut ids: Vec<&str> = parts.iter().map(String::as_str).collect();
    ids.sort_unstable();
    let mut h: u32 = 0x811c_9dc5;
    let mut eat = |b: u8| {
        h ^= u32::from(b);
        h = h.wrapping_mul(0x0100_0193);
    };
    profile.id().bytes().for_each(&mut eat);
    for id in ids {
        eat(b';');
        id.bytes().for_each(&mut eat);
    }
    h.max(1)
}

/// The speeds of `p` against `base` at the reference ride: (flat, climb).
pub fn gains(base: &RiderProfile, p: &RiderProfile) -> (f64, f64) {
    gains_at_power(base, p, REFERENCE_POWER_W)
}

/// The speeds of `p` against `base` at `power_w`: (flat, climb).
pub fn gains_at_power(base: &RiderProfile, p: &RiderProfile, power_w: f64) -> (f64, f64) {
    let rel = |grade: f64| {
        let env = Environment::with_grade(grade);
        steady_speed(p, &env, power_w) / steady_speed(base, &env, power_w) - 1.0
    };
    (rel(0.0), rel(CLIMB_GRADE))
}

/// Watts `to` saves against `from` holding `speed_mps` on the flat in
/// still air, with the drafting `drag_factor` (1 = alone in the wind).
/// For a pure CdA change: ½ ρ ΔCdA v³ / η (spec 4G: 0.010 m² ≈ 3.6 W at
/// 30 km/h, 8.4 W at 40).
pub fn watts_saved(
    from: &RiderProfile,
    to: &RiderProfile,
    speed_mps: f64,
    drag_factor: f64,
) -> f64 {
    let env = Environment::with_grade(0.0).with_drag_factor(drag_factor);
    steady_state_power(from, &env, speed_mps) - steady_state_power(to, &env, speed_mps)
}

/// The share of `kind`'s change from `base` (the profile) to `raw` that
/// stays within the kind's budget at every reference power: the kind's
/// value alone, moved that share of the way, against the profile
/// (1 = all of it; spec 4G *Caps*, Q27 (b)).
pub fn kept_share(kind: Kind, profile: ProfileId, base: &BuildParams, raw: &BuildParams) -> f64 {
    let reference = base.rider_profile(profile, REFERENCE_RIDER_KG);
    let (flat_budget, climb_budget) = kind.budget();
    let within = |t: f64| {
        let p = kind
            .with(base, &base.lerp(raw, t))
            .rider_profile(profile, REFERENCE_RIDER_KG);
        REFERENCE_POWERS_W.iter().all(|w| {
            let (flat, climb) = gains_at_power(&reference, &p, *w);
            flat.abs() <= flat_budget && climb.abs() <= climb_budget
        })
    };
    if within(1.0) {
        return 1.0;
    }
    // The largest share that stays within the budget (one value: the
    // gains grow steadily with the share).
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..60 {
        let mid = 0.5 * (lo + hi);
        if within(mid) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    lo
}

/// The build of a bike of `profile` with `parts` (ids; see
/// [`PartTable::fitted`]), each kind capped (module docs).
pub fn build(table: &PartTable, profile: ProfileId, parts: &[String]) -> Build {
    let fitted = table.fitted(profile, parts);
    if fitted.is_empty() {
        return Build::stock(profile);
    }
    let base = BuildParams::of(profile);
    let (mut bike_g, mut kit_g) = (0i64, 0i64);
    let (mut rolling, mut aero, mut efficiency) = (0i32, 0i32, 0i32);
    let (mut kit_aero, mut kit_efficiency) = (0i32, 0i32);
    for p in &fitted {
        let stock = table.base(&p.slot, profile).map_or(0, |b| b.weight_g);
        let d = i64::from(p.weight_g) - i64::from(stock);
        rolling += p.rolling;
        if p.is_kit() {
            if KIT_WEIGHT_SLOTS.contains(&p.slot.as_str()) {
                kit_g += d;
            }
            kit_aero += p.aero;
            kit_efficiency += p.efficiency;
        } else {
            bike_g += d;
            aero += p.aero;
            efficiency += p.efficiency;
        }
    }
    let floor = min_bike_mass_kg(profile.bike()).min(base.bike_mass_kg);
    let summed = base.bike_mass_kg + bike_g as f64 / 1000.0;
    let kit_mass_kg = kit_g as f64 / 1000.0;
    let raw = BuildParams {
        bike_mass_kg: summed.max(floor) + kit_mass_kg,
        cda_m2: (base.cda_m2
            - f64::from(aero) * AERO_STEP_M2
            - f64::from(kit_aero) * KIT_AERO_STEP_M2)
            .max(0.1),
        crr: base.crr * (1.0 + f64::from(rolling) * ROLLING_STEP).max(0.1),
        drivetrain_efficiency: (base.drivetrain_efficiency
            + f64::from(efficiency) * EFFICIENCY_STEP
            + f64::from(kit_efficiency) * KIT_EFFICIENCY_STEP)
            .min(0.999),
    };
    let reference = base.rider_profile(profile, REFERENCE_RIDER_KG);
    // Each kind within its own budget at every reference power (Q27 (b)).
    let mut kept = [1.0; 4];
    let mut params = base;
    for kind in Kind::ALL {
        let t = kept_share(kind, profile, &base, &raw);
        kept[kind.index()] = t;
        params = kind.with(&params, &base.lerp(&raw, t));
    }
    let (flat_gain, climb_gain) = gains(
        &reference,
        &params.rider_profile(profile, REFERENCE_RIDER_KG),
    );
    Build {
        profile,
        parts: fitted.iter().map(|p| p.id.clone()).collect(),
        raw,
        params,
        mass_floored: summed < floor,
        kit_mass_kg,
        kept,
        flat_gain,
        climb_gain,
    }
}

/// What a change of build is worth, for the cards (spec 4G, v3.05): the
/// watts saved at [`SCORE_SPEEDS_KMH`] on the flat (alone in the wind)
/// and the speed gain at the reference ride on the flat and at 6 %.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Benefit {
    /// Watts saved at the same speed (positive = less power needed).
    pub watts: [f64; 3],
    pub flat: f64,
    pub climb: f64,
    /// The weight difference (kg; negative = lighter).
    pub mass_kg: f64,
    /// The drag area changed (an aero item: its effect grows with speed).
    pub aero: bool,
    /// The resulting build is at the cap.
    pub capped: bool,
}

impl Benefit {
    /// The benefit of going from `from` to `to`.
    pub fn between(from: &Build, to: &Build) -> Self {
        let a = from.rider_profile(REFERENCE_RIDER_KG);
        let b = to.rider_profile(REFERENCE_RIDER_KG);
        Self {
            watts: SCORE_SPEEDS_KMH.map(|k| watts_saved(&a, &b, k / 3.6, 1.0)),
            flat: to.flat_gain - from.flat_gain,
            climb: to.climb_gain - from.climb_gain,
            mass_kg: to.params.bike_mass_kg - from.params.bike_mass_kg,
            aero: (to.params.cda_m2 - from.params.cda_m2).abs() > 1e-9,
            capped: to.capped(),
        }
    }

    /// Nothing changes.
    pub fn is_none(&self) -> bool {
        self.flat.abs() < 5e-5
            && self.climb.abs() < 5e-5
            && self.watts.iter().all(|w| w.abs() < 0.05)
    }

    /// The card line: aero items by speed ("2 W @25, 6 W @35, 12 W @45
    /// km/h; +0.4 % flat, +0.1 % at 6 % – pays off above ~30 km/h"),
    /// weight items by the climb ("−300 g: +0.4 % at 6 %, +0.1 % flat").
    pub fn line(&self) -> String {
        let e = Effect {
            flat: self.flat,
            climb: self.climb,
            mass_kg: self.mass_kg,
            capped: self.capped,
        };
        if self.is_none() {
            return "no effect on the speed".into();
        }
        if self.aero {
            let w: Vec<String> = self
                .watts
                .iter()
                .zip(SCORE_SPEEDS_KMH)
                .map(|(w, k)| format!("{} W @{k:.0}", signed_watts(*w)))
                .collect();
            let mut s = format!("{} km/h; {}", w.join(", "), e.line());
            if self.watts[0] > 0.0 {
                s.push_str(&format!(" – pays off above ~{AERO_PAYS_OFF_KMH:.0} km/h"));
            }
            s
        } else if self.mass_kg.abs() >= 0.0005 {
            let g = (self.mass_kg * 1000.0).round();
            let grams = if g < 0.0 {
                format!("−{:.0} g", -g)
            } else {
                format!("+{g:.0} g")
            };
            format!(
                "{grams}: {} at {:.0} %, {} flat{}",
                pct(self.climb),
                CLIMB_GRADE * 100.0,
                pct(self.flat),
                if self.capped { ", capped" } else { "" }
            )
        } else {
            e.line()
        }
    }
}

/// "+2", "−1", "0" (watts, whole or one decimal below 10).
fn signed_watts(w: f64) -> String {
    let v = if w.abs() < 10.0 {
        (w * 10.0).round() / 10.0
    } else {
        w.round()
    };
    if v == 0.0 {
        "0".into()
    } else if v < 0.0 {
        format!("−{}", trim(-v))
    } else {
        format!("+{}", trim(v))
    }
}

fn trim(v: f64) -> String {
    if v.fract() == 0.0 {
        format!("{v:.0}")
    } else {
        format!("{v:.1}")
    }
}

/// "+0.4 %", "−0.6 %", "±0.0 %" (a tenth of a percent).
fn pct(x: f64) -> String {
    let v = (x * 1000.0).round() / 10.0;
    if v == 0.0 {
        "±0.0 %".to_string()
    } else if v < 0.0 {
        format!("−{:.1} %", -v)
    } else {
        format!("+{v:.1} %")
    }
}

/// The benefit score of catalogue item `id` on a bike of `profile`: what
/// it gains over the standard (base) item of its slot, alone (spec 4C:
/// "TT helmet: +0.3 % flat"); `None` for unknown or unfitting ids.
pub fn score(table: &PartTable, profile: ProfileId, id: &str) -> Option<Benefit> {
    let p = table.get(id)?;
    if !p.fits(profile) {
        return None;
    }
    let stock = Build::stock(profile);
    Some(Benefit::between(
        &stock,
        &build(table, profile, &[id.to_string()]),
    ))
}

/// What one part tile of the bike stand shows (spec §14 Phase 4, 4G
/// *Tiles*): the speed the part gives in its slot **against the slot's
/// base part**, on this bike as it is (the other parts fitted), within
/// the caps – what the rider really gets – at the reference ride (250 W,
/// 75 kg, steady state) on flat asphalt and on the 6 % climb.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PartGain {
    /// Speed against the base part, flat and climb (0.008 = 0.8 % faster).
    pub flat: f64,
    pub climb: f64,
    /// The same before the caps (what the part would be worth without
    /// them).
    pub uncapped_flat: f64,
    pub uncapped_climb: f64,
    /// The part's weight against the slot's base part (grams; negative =
    /// lighter).
    pub mass_g: i64,
    /// The caps cut the part's effect on this bike.
    pub capped: bool,
    /// The bike sits on the mass floor with the part (a weight saving
    /// below it does not count).
    pub floored: bool,
}

impl PartGain {
    /// The gain between the bike with the slot's base part (`without`)
    /// and with the part (`with`); `mass_g`: the part's weight against
    /// the base part.
    pub fn between(without: &Build, with: &Build, mass_g: i64) -> Self {
        let raw = |b: &Build| {
            let reference = BuildParams::of(b.profile).rider_profile(b.profile, REFERENCE_RIDER_KG);
            gains(
                &reference,
                &b.raw.rider_profile(b.profile, REFERENCE_RIDER_KG),
            )
        };
        let (wf, wc) = raw(with);
        let (of, oc) = raw(without);
        let flat = with.flat_gain - without.flat_gain;
        let climb = with.climb_gain - without.climb_gain;
        let (uncapped_flat, uncapped_climb) = (wf - of, wc - oc);
        Self {
            flat,
            climb,
            uncapped_flat,
            uncapped_climb,
            mass_g,
            capped: (with.capped() || without.capped())
                && ((uncapped_flat - flat).abs() > 5e-5 || (uncapped_climb - climb).abs() > 5e-5),
            floored: with.mass_floored,
        }
    }

    /// No speed change at all (a base part, a chain of the same weight).
    pub fn is_none(&self) -> bool {
        self.flat.abs() < 5e-5 && self.climb.abs() < 5e-5
    }

    /// The tile's line: "+0.8 % flat · −0.2 % climb" (a tenth of a
    /// percent; "· capped" when the caps cut it).
    pub fn line(&self) -> String {
        let mut s = gain_pair(self.flat, self.climb);
        if self.capped {
            s.push_str(" · capped");
        }
        s
    }

    /// The weight line: "−240 g", "+1,150 g", "same weight".
    pub fn grams(&self) -> String {
        match self.mass_g.cmp(&0) {
            std::cmp::Ordering::Equal => "same weight".into(),
            _ => signed_grams(self.mass_g),
        }
    }
}

/// Grams with a thousands separator: "950 g", "1,240 g", "12,000 g"
/// (bug 2026-11-17: the bike stand's tiles showed "1240 g").
pub fn grams(g: u64) -> String {
    let digits = g.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    format!("{out} g")
}

/// A weight difference: "−1,240 g", "+150 g", "0 g".
pub fn signed_grams(g: i64) -> String {
    let sign = match g.cmp(&0) {
        std::cmp::Ordering::Less => "−",
        std::cmp::Ordering::Equal => "",
        std::cmp::Ordering::Greater => "+",
    };
    format!("{sign}{}", grams(g.unsigned_abs()))
}

/// "+0.8 % flat · −0.2 % climb": a speed pair at the reference ride.
pub fn gain_pair(flat: f64, climb: f64) -> String {
    format!("{} flat · {} climb", pct(flat), pct(climb))
}

/// `others` with `slot` taken by `part` (`None`: left to the slot's base
/// part); unknown ids are kept.
fn with_in_slot(
    table: &PartTable,
    others: &[String],
    slot: &str,
    part: Option<&str>,
) -> Vec<String> {
    let mut ids: Vec<String> = others
        .iter()
        .filter(|id| table.get(id).is_none_or(|p| p.slot != slot))
        .cloned()
        .collect();
    if let Some(id) = part {
        ids.push(id.to_string());
    }
    ids
}

/// The ids of the two builds of a tile: (the slot's base part, `part`) in
/// `part`'s slot, the other slots from `others`; `None` for an unknown
/// part.
pub fn tile_ids(
    table: &PartTable,
    others: &[String],
    part: &str,
) -> Option<(Vec<String>, Vec<String>)> {
    let p = table.get(part)?;
    Some((
        with_in_slot(table, others, &p.slot, None),
        with_in_slot(table, others, &p.slot, (!p.base).then_some(part)),
    ))
}

/// The weight of `part` against its slot's base part on `profile` (g).
pub fn grams_over_base(table: &PartTable, profile: ProfileId, part: &str) -> Option<i64> {
    let p = table.get(part)?;
    let base = table.base(&p.slot, profile).map_or(0, |b| b.weight_g);
    Some(i64::from(p.weight_g) - i64::from(base))
}

/// The tile gain of catalogue part `part` on a bike of `profile` whose
/// other parts are `others` ([`PartGain`]); `None` for unknown parts and
/// parts that do not fit the bike.
pub fn part_gain(
    table: &PartTable,
    profile: ProfileId,
    others: &[String],
    part: &str,
) -> Option<PartGain> {
    if !table.get(part)?.fits(profile) {
        return None;
    }
    let (without, with) = tile_ids(table, others, part)?;
    Some(PartGain::between(
        &build(table, profile, &without),
        &build(table, profile, &with),
        grams_over_base(table, profile, part)?,
    ))
}

/// The best kit item of every kit slot for `profile` (by its own score,
/// flat and climb together; a skinsuit's covered slots are left out):
/// the "best kit" of the calibration (spec 4C) and the dev tools.
pub fn best_kit(table: &PartTable, profile: ProfileId) -> Vec<String> {
    let mut out: Vec<&PartPhysics> = Vec::new();
    for slot in KIT_SLOTS {
        let best = table
            .parts()
            .iter()
            .filter(|p| p.slot == slot && !p.base && p.fits(profile))
            .map(|p| (build(table, profile, std::slice::from_ref(&p.id)), p))
            .filter(|(b, _)| b.flat_gain > 0.0 || b.climb_gain > 0.0)
            .max_by(|a, b| {
                (a.0.flat_gain + a.0.climb_gain).total_cmp(&(b.0.flat_gain + b.0.climb_gain))
            });
        if let Some((_, p)) = best {
            out.push(p);
        }
    }
    let covered: Vec<String> = out.iter().flat_map(|p| p.covers.clone()).collect();
    out.into_iter()
        .filter(|p| !covered.contains(&p.slot))
        .map(|p| p.id.clone())
        .collect()
}

/// The fastest part of every slot for `profile` (by its own effect, flat
/// and climb together; slots where nothing is faster than the base part
/// keep it): the "best build" the caps are made for (dev tools, tests).
pub fn best_parts(table: &PartTable, profile: ProfileId) -> Vec<String> {
    let mut out = Vec::new();
    for slot in table.slots().into_iter().filter(|s| !is_kit_slot(s)) {
        let best = table
            .parts()
            .iter()
            .filter(|p| p.slot == slot && !p.base && p.fits(profile))
            .map(|p| (build(table, profile, std::slice::from_ref(&p.id)), p))
            .filter(|(b, _)| b.flat_gain > 0.0 || b.climb_gain > 0.0)
            .max_by(|a, b| {
                (a.0.flat_gain + a.0.climb_gain).total_cmp(&(b.0.flat_gain + b.0.climb_gain))
            });
        if let Some((_, p)) = best {
            out.push(p.id.clone());
        }
    }
    out
}

/// The physics a rider rides with: `base` (their weight and the frame's
/// profile, as the Hello or the workshop named it) and the bike's `build`
/// under `mode`.
pub fn effective(mode: PhysicsMode, base: &RiderProfile, build: Option<&Build>) -> RiderProfile {
    match mode {
        PhysicsMode::Equal => RiderProfile::curated(EQUAL_PROFILE, base.rider_mass_kg),
        PhysicsMode::Profile => *base,
        PhysicsMode::Open => match build {
            Some(b) if b.profile == base.bike && !b.is_stock() => {
                b.rider_profile(base.rider_mass_kg)
            }
            _ => *base,
        },
    }
}

/// The effect of a change of build at the reference ride, for the cards.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Effect {
    /// Speed difference on the flat and on the climb (shares).
    pub flat: f64,
    pub climb: f64,
    /// Bike mass difference (kg).
    pub mass_kg: f64,
    /// The resulting build is at the cap.
    pub capped: bool,
}

impl Effect {
    /// "+0.4 % flat, −0.6 % at 6 %, capped" (to a tenth of a percent).
    pub fn line(&self) -> String {
        let pct = |x: f64| {
            let v = (x * 1000.0).round() / 10.0;
            if v == 0.0 {
                "±0.0 %".to_string()
            } else if v < 0.0 {
                format!("−{:.1} %", -v)
            } else {
                format!("+{v:.1} %")
            }
        };
        let mut s = format!(
            "{} flat, {} at {:.0} %",
            pct(self.flat),
            pct(self.climb),
            CLIMB_GRADE * 100.0
        );
        if self.capped {
            s.push_str(", capped");
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t() -> &'static PartTable {
        PartTable::shipped()
    }

    fn ids(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    /// Regression (2026-11-17): weights over 1,000 g on the bike stand's
    /// tiles had no thousands separator.
    #[test]
    fn weights_have_a_thousands_separator() {
        assert_eq!(grams(0), "0 g");
        assert_eq!(grams(950), "950 g");
        assert_eq!(grams(1000), "1,000 g");
        assert_eq!(grams(1240), "1,240 g");
        assert_eq!(grams(12_000), "12,000 g");
        assert_eq!(grams(1_234_567), "1,234,567 g");
        assert_eq!(signed_grams(-1240), "−1,240 g");
        assert_eq!(signed_grams(150), "+150 g");
        let gain = |mass_g| PartGain {
            mass_g,
            ..PartGain::default()
        };
        assert_eq!(gain(-1650).grams(), "−1,650 g");
        assert_eq!(gain(2100).grams(), "+2,100 g");
        assert_eq!(gain(-240).grams(), "−240 g");
        assert_eq!(gain(0).grams(), "same weight");
    }

    fn best_parts(profile: ProfileId) -> Vec<String> {
        super::best_parts(t(), profile)
    }

    /// What `kind` alone gives on `b` at `power_w`: (flat, climb).
    fn kind_gains(b: &Build, kind: Kind, power_w: f64) -> (f64, f64) {
        let base = BuildParams::of(b.profile);
        let reference = base.rider_profile(b.profile, REFERENCE_RIDER_KG);
        let p = kind
            .with(&base, &b.params)
            .rider_profile(b.profile, REFERENCE_RIDER_KG);
        gains_at_power(&reference, &p, power_w)
    }

    /// Whether `kind` sits on its budget (`sign` +1: fast, −1: slow) on
    /// the flat or the climb at one of the reference powers.
    fn at_cap(b: &Build, kind: Kind, sign: f64) -> bool {
        let (flat_budget, climb_budget) = kind.budget();
        REFERENCE_POWERS_W.iter().any(|w| {
            let (flat, climb) = kind_gains(b, kind, *w);
            (flat - sign * flat_budget).abs() < 1e-6 || (climb - sign * climb_budget).abs() < 1e-6
        })
    }

    /// The best build of every profile (for the spec's table; run with
    /// `--nocapture`).
    #[test]
    fn best_builds_per_profile() {
        for profile in ProfileId::ALL {
            for kit in [false, true] {
                let mut parts = best_parts(profile);
                if kit {
                    parts.extend(best_kit(t(), profile));
                }
                let b = build(t(), profile, &parts);
                let kinds: Vec<String> = Kind::ALL
                    .iter()
                    .map(|k| {
                        let (f, c) = kind_gains(&b, *k, REFERENCE_POWER_W);
                        format!(
                            "{} {:+.2}/{:+.2} kept {:.2}",
                            k.id(),
                            f * 100.0,
                            c * 100.0,
                            b.kept(*k)
                        )
                    })
                    .collect();
                println!(
                    "{:14} {:4} {:+.2} % flat {:+.2} % climb {:.2} kg | {}",
                    profile.id(),
                    if kit { "kit" } else { "bike" },
                    b.flat_gain * 100.0,
                    b.climb_gain * 100.0,
                    b.params.bike_mass_kg,
                    kinds.join(" | ")
                );
                // The folding bike (spec 2.5.1) has no bike parts for sale
                // yet: only the kit helps it.
                assert!(!b.parts.is_empty() || (profile == ProfileId::Folding && !kit));
            }
        }
    }

    /// The kit's benefit scores on the road bike (for the spec's table;
    /// run with `--nocapture`).
    #[test]
    fn kit_scores_table() {
        for p in t().parts().iter().filter(|p| p.is_kit() && !p.base) {
            let b = score(t(), ProfileId::Road, &p.id).unwrap();
            println!("{:24} {}", p.id, b.line());
        }
        let kit = best_kit(t(), ProfileId::Road);
        let b = build(t(), ProfileId::Road, &kit);
        println!(
            "best kit {:+.2} % flat {:+.2} % climb: {}",
            b.flat_gain * 100.0,
            b.climb_gain * 100.0,
            kit.join(",")
        );
    }

    #[test]
    fn the_shipped_table_parses_and_has_a_base_for_every_slot() {
        let table = t();
        // 99 + the 20 cranksets, cassettes and chains of the groupsets (v3.15)
        // + the "newk it" frameset (v7.15) + the folding bike's 10 base
        // parts (v7.17) + the two free hats, the red fedora and the
        // Christmas hat, + the free glasses and the seven cycling glasses
        // (4C *Cycling glasses*) + their free and the self-tinting lens.
        assert_eq!(table.parts().len(), 142);
        for profile in ProfileId::ALL {
            for slot in table.slots() {
                assert!(table.base(slot, profile).is_some(), "{slot} {profile:?}");
            }
            assert_eq!(table.base("frame", profile).unwrap().profile, Some(profile));
        }
        assert!(PartTable::parse("[[part]]\nid = 1").is_err());
    }

    #[test]
    fn no_parts_is_the_profile_itself() {
        for profile in ProfileId::ALL {
            let b = build(t(), profile, &[]);
            assert_eq!(b, Build::stock(profile));
            assert_eq!(b.rider_profile(70.0), RiderProfile::curated(profile, 70.0));
            assert_eq!(b.hash(), 0);
            // Base parts, unknown ids and parts of other bike types count
            // as the base part.
            let same = build(
                t(),
                profile,
                &ids(&["tyres.road.base", "rocket.wheels", "frame.mtb.upper"])
                    .into_iter()
                    .filter(|id| !t().get(id).is_some_and(|p| p.fits(profile)))
                    .collect::<Vec<_>>(),
            );
            assert!(same.is_stock(), "{profile:?}: {:?}", same.parts);
        }
        // An MTB frame on a road bike is not fitted.
        assert!(build(t(), ProfileId::Road, &ids(&["frame.mtb.upper"])).is_stock());
        // An aero frame only on the aero profile.
        assert!(build(t(), ProfileId::Road, &ids(&["frame.road-aero.top"])).is_stock());
        assert!(!build(t(), ProfileId::RoadAero, &ids(&["frame.road-aero.top"])).is_stock());
    }

    /// Each class steps the value by its curated amount; weights are real.
    #[test]
    fn class_steps_per_part_class() {
        let road = ProfileId::Road.profile();
        // Race tyres: rolling −2 (−8 % Crr), 200 g lighter than the base.
        let b = build(t(), ProfileId::Road, &ids(&["tyres.road.race"]));
        assert!(!b.capped());
        assert!((b.params.crr - road.crr * 0.92).abs() < 1e-12);
        assert!((b.params.bike_mass_kg - (road.bike_mass_kg - 0.2)).abs() < 1e-9);
        assert_eq!(b.params.cda_m2, road.cda_m2);
        // Training tyres: rolling +1, slower.
        let slow = build(t(), ProfileId::Road, &ids(&["tyres.road.training"]));
        assert!((slow.params.crr - road.crr * 1.04).abs() < 1e-12);
        assert!(slow.flat_gain < 0.0);
        // The disc: aero +2 (−0.008 m² CdA) on the TT bike.
        let tt = ProfileId::TimeTrial.profile();
        let disc = build(t(), ProfileId::TimeTrial, &ids(&["wheels.tt.disc"]));
        assert!((disc.raw.cda_m2 - (tt.cda_m2 - 2.0 * AERO_STEP_M2)).abs() < 1e-12);
        // Alone it is past the aero budget (+0.89 % flat at 400 W against
        // 0.6 %): kept as far as the budget goes.
        assert!(disc.kind_capped(Kind::Aero) && !disc.kind_capped(Kind::Weight));
        assert!(disc.params.cda_m2 < tt.cda_m2 - AERO_STEP_M2);
        // A top-tube bag: aero −1, more drag.
        let bag = build(t(), ProfileId::Road, &ids(&["bag.top_tube"]));
        assert!((bag.params.cda_m2 - (road.cda_m2 + AERO_STEP_M2)).abs() < 1e-12);
        assert!(bag.flat_gain < 0.0);
        // An electronic top groupset: efficiency +1 (+0.3 %).
        let g = build(
            t(),
            ProfileId::Road,
            &ids(&["groupset.road-electronic.top"]),
        );
        assert!(
            (g.params.drivetrain_efficiency - (road.drivetrain_efficiency + EFFICIENCY_STEP)).abs()
                < 1e-12
        );
        // Every single part is a small effect: well inside the band.
        for p in t().parts().iter().filter(|p| !p.base) {
            for profile in ProfileId::ALL.into_iter().filter(|q| p.fits(*q)) {
                let b = build(t(), profile, std::slice::from_ref(&p.id));
                assert!(b.flat_gain.abs() < 0.012, "{} {profile:?}: {b:?}", p.id);
                assert_eq!(b.parts, vec![p.id.clone()]);
            }
        }
    }

    /// Lighter parts help on the climb more than on the flat; drag the
    /// other way round.
    #[test]
    fn weight_counts_uphill_and_drag_on_the_flat() {
        let light = build(
            t(),
            ProfileId::Road,
            &ids(&["seatpost.carbon", "saddle.road.top"]),
        );
        assert!(light.climb_gain > 2.0 * light.flat_gain && light.flat_gain > 0.0);
        let aero = build(t(), ProfileId::Road, &ids(&["cockpit.road.integrated"]));
        assert!(aero.flat_gain > aero.climb_gain);
    }

    /// A stacked best build's capped kinds sit exactly on their budgets;
    /// nothing gets past the caps.
    #[test]
    fn stacked_best_builds_hit_exactly_the_kind_budgets() {
        let mut hit = 0;
        // Not the folding bike (spec 2.5.1): no bike parts for sale yet.
        for profile in ProfileId::ALL
            .into_iter()
            .filter(|p| *p != ProfileId::Folding)
        {
            let parts = best_parts(profile);
            let b = build(t(), profile, &parts);
            assert!(b.flat_gain <= FLAT_CAP + 1e-12, "{profile:?}: {b:?}");
            assert!(b.climb_gain <= CLIMB_CAP + 1e-12, "{profile:?}: {b:?}");
            assert!(
                b.flat_gain > 0.0 && b.climb_gain > 0.0,
                "{profile:?}: {b:?}"
            );
            for kind in Kind::ALL {
                if b.kind_capped(kind) {
                    // On its budget: flat or climb at the boundary (1e-6)
                    // at one of the reference powers.
                    assert!(at_cap(&b, kind, 1.0), "{profile:?} {kind:?}: {b:?}");
                    hit += 1;
                }
            }
        }
        // The aero road bike's best build (aero frame, wheels, cockpit)
        // is past the aero budget and lands on it; its other kinds keep
        // all of their change.
        let aero = build(t(), ProfileId::RoadAero, &best_parts(ProfileId::RoadAero));
        assert!(aero.kind_capped(Kind::Aero), "{aero:?}");
        assert!(at_cap(&aero, Kind::Aero, 1.0), "{aero:?}");
        assert!(!aero.kind_capped(Kind::Drivetrain), "{aero:?}");
        assert!(hit >= 1);
    }

    /// A build is within ±cap the other way too (a heavy, draggy build).
    #[test]
    fn slow_builds_are_capped_too() {
        let table = PartTable::parse(
            r#"
[[part]]
id = "frame.road.base"
slot = "frame"
tier = "base"
weight_g = 1350
fits = ["road"]
profile = "road"
[[part]]
id = "bag.base"
slot = "bag"
tier = "base"
weight_g = 0
fits = ["road"]
[[part]]
id = "bag.anchor"
slot = "bag"
tier = "top"
weight_g = 9000
fits = ["road"]
aero = -9
"#,
        )
        .unwrap();
        assert_eq!(table.get("bag.anchor").unwrap().aero, -CLASS_RANGE);
        let b = build(&table, ProfileId::Road, &ids(&["bag.anchor"]));
        assert!(b.capped());
        assert!(b.flat_gain >= -FLAT_CAP - 1e-12 && b.climb_gain >= -CLIMB_CAP - 1e-12);
        // 9 kg more and two aero steps of drag: both sit on their
        // budgets' lower edges, the tyres and the drivetrain untouched.
        assert!(at_cap(&b, Kind::Weight, -1.0), "{b:?}");
        assert!(at_cap(&b, Kind::Aero, -1.0), "{b:?}");
        assert!(!b.kind_capped(Kind::Rolling) && !b.kind_capped(Kind::Drivetrain));
    }

    /// The mass floor: 6.8 kg for road, TT and gravel bikes, 9.0 kg for
    /// mountain bikes.
    #[test]
    fn minimum_bike_mass() {
        assert_eq!(min_bike_mass_kg(BikeType::Road), 6.8);
        assert_eq!(min_bike_mass_kg(BikeType::Mountain), 9.0);
        // The climbing frame is 6.8 kg already: every lighter part hits
        // the floor.
        let light = build(
            t(),
            ProfileId::RoadClimbing,
            &ids(&[
                "frame.road-climbing.top",
                "wheels.road-carbon.top",
                "seatpost.carbon",
            ]),
        );
        assert!(light.mass_floored);
        assert_eq!(light.raw.bike_mass_kg, 6.8);
        assert!(light.params.bike_mass_kg >= 6.8);
        for profile in ProfileId::ALL {
            let b = build(t(), profile, &best_parts(profile));
            assert!(
                b.params.bike_mass_kg >= min_bike_mass_kg(profile.bike()) - 1e-12,
                "{profile:?}: {b:?}"
            );
        }
        let mtb = build(
            t(),
            ProfileId::Mountain,
            &ids(&[
                "frame.mtb.upper",
                "groupset.mtb.top",
                "tyres.mtb.xc",
                "seatpost.carbon",
            ]),
        );
        assert!(mtb.params.bike_mass_kg >= 9.0);
    }

    /// Profile ignores parts, Equal equalises, Open applies them within
    /// the caps.
    #[test]
    fn the_three_race_modes() {
        let base = RiderProfile::curated(ProfileId::TimeTrial, 68.0);
        let b = build(
            t(),
            ProfileId::TimeTrial,
            &ids(&["wheels.tt.disc", "tyres.road.race"]),
        );
        let open = effective(PhysicsMode::Open, &base, Some(&b));
        assert_eq!(open, b.rider_profile(68.0));
        assert!(open.cda_m2 < base.cda_m2 && open.crr < base.crr);
        assert_eq!(effective(PhysicsMode::Profile, &base, Some(&b)), base);
        let eq = effective(PhysicsMode::Equal, &base, Some(&b));
        assert_eq!(eq, RiderProfile::curated(EQUAL_PROFILE, 68.0));
        let other = RiderProfile::curated(ProfileId::Mountain, 68.0);
        assert_eq!(effective(PhysicsMode::Equal, &other, None), eq);
        // A build of another profile than the rider's is not used.
        assert_eq!(effective(PhysicsMode::Open, &other, Some(&b)), other);
        assert_eq!(effective(PhysicsMode::Open, &base, None), base);
        // Defaults: Profile for races and group rides, Open for time trials.
        assert_eq!(
            PhysicsMode::for_event(&EventKind::Race {
                length_m: 1000.0,
                laps: None
            }),
            PhysicsMode::Profile
        );
        assert_eq!(
            PhysicsMode::for_event(&EventKind::GroupRide { target_w: 150.0 }),
            PhysicsMode::Profile
        );
        assert_eq!(
            PhysicsMode::for_event(&EventKind::TimeTrial {
                length_m: 1000.0,
                laps: None
            }),
            PhysicsMode::Open
        );
        for m in PhysicsMode::ALL {
            assert_eq!(PhysicsMode::parse(m.id()), Some(m));
        }
        assert_eq!(PhysicsMode::parse("pay-to-win"), None);
    }

    #[test]
    fn hashes_and_effect_lines() {
        let a = build(
            t(),
            ProfileId::Road,
            &ids(&["tyres.road.race", "wheels.road-carbon.top"]),
        );
        let b = build(
            t(),
            ProfileId::Road,
            &ids(&["wheels.road-carbon.top", "tyres.road.race"]),
        );
        assert_eq!(a.hash(), b.hash());
        assert_eq!(a.parts, b.parts, "slot order, not the order sent");
        assert_ne!(a.hash(), 0);
        assert_ne!(
            a.hash(),
            build(t(), ProfileId::Road, &ids(&["tyres.road.race"])).hash()
        );
        assert_ne!(
            build_hash(ProfileId::Road, &ids(&["x"])),
            build_hash(ProfileId::RoadAero, &ids(&["x"]))
        );
        let e = a.effect_from(&Build::stock(ProfileId::Road));
        assert!(e.flat > 0.0 && e.mass_kg < 0.0);
        let line = e.line();
        assert!(
            line.starts_with('+') && line.contains("flat") && line.contains("at 6 %"),
            "{line}"
        );
        let back = Build::stock(ProfileId::Road).effect_from(&a);
        assert!(back.line().starts_with('−'), "{}", back.line());
        let capped = Effect {
            flat: 0.004,
            climb: -0.006,
            mass_kg: 0.0,
            capped: true,
        };
        assert_eq!(capped.line(), "+0.4 % flat, −0.6 % at 6 %, capped");
    }

    /// Spec 4G (v3.05): a CdA saving gives ½ ρ ΔCdA v³ / η – the spec's
    /// table for 0.010 m² (worked out with ρ = 1.2; our air is 1.225 kg/m³,
    /// so the table is scaled by 1.225 / 1.2) within 2 %; nothing at a
    /// standstill, growing with speed, less in the draft.
    #[test]
    fn aero_watts_grow_with_the_cube_of_speed() {
        let a = RiderProfile::curated(ProfileId::Road, 75.0);
        let b = RiderProfile {
            cda_m2: a.cda_m2 - 0.010,
            ..a
        };
        let k = ocw_core::AIR_DENSITY / 1.2;
        for (kmh, w) in [
            (15.0, 0.4),
            (20.0, 1.1),
            (25.0, 2.1),
            (30.0, 3.6),
            (35.0, 5.6),
            (40.0, 8.4),
            (45.0, 12.0),
            (50.0, 16.5),
        ] {
            let got = watts_saved(&a, &b, kmh / 3.6, 1.0);
            let want = w * k;
            // The spec rounds to a tenth of a watt.
            assert!(
                (got - want).abs() <= want * 0.02 + 0.05,
                "{kmh} km/h: {got:.2} W, spec {want:.2} W"
            );
        }
        assert_eq!(watts_saved(&a, &b, 0.0, 1.0), 0.0);
        let mut last = 0.0;
        for kmh in 1..60 {
            let w = watts_saved(&a, &b, f64::from(kmh) / 3.6, 1.0);
            assert!(w > last, "{kmh}");
            last = w;
        }
        // In the draft (30 % less drag) the part saves 30 % less.
        let alone = watts_saved(&a, &b, 40.0 / 3.6, 1.0);
        let draft = watts_saved(&a, &b, 40.0 / 3.6, 0.7);
        assert!((draft / alone - 0.7).abs() < 1e-9, "{draft} {alone}");
    }

    /// The benefit scores of the kit (spec 4C): the TT helmet beats the
    /// standard helmet, a TT helmet and a skinsuit are about +0.5 % on the
    /// flat (a third of the cap), a typical single upgrade 0.1–0.3 %;
    /// comfort items score nothing; light items show their climb gain.
    #[test]
    fn kit_scores_against_the_standard_item() {
        let s = |id: &str| score(t(), ProfileId::Road, id).unwrap();
        let tt = s("helmet.tt.top");
        assert!(tt.aero && tt.flat > 0.0025 && tt.flat < 0.0035, "{tt:?}");
        assert!(tt.watts[0] > 0.0 && tt.watts[2] > 2.0 * tt.watts[1] * 0.9);
        assert!(tt.watts[0] < tt.watts[1] && tt.watts[1] < tt.watts[2]);
        assert!(tt.line().contains("pays off above"), "{}", tt.line());
        assert!(tt.flat > s("helmet.aero-road.top").flat);
        let both = build(
            t(),
            ProfileId::Road,
            &ids(&["helmet.tt.top", "jersey.skinsuit.top"]),
        );
        assert!(
            (0.004..0.006).contains(&both.flat_gain),
            "TT helmet + skinsuit ≈ +0.5 %: {both:?}"
        );
        for id in [
            "jersey.aero.upper",
            "shorts.aero.upper",
            "socks.aero.upper",
            "shoes.overshoes.mid",
            "helmet.aero-road.top",
        ] {
            let b = s(id);
            assert!((0.0007..0.0031).contains(&b.flat), "{id}: {b:?}");
        }
        for id in [
            "gloves.full.mid",
            "gloves.winter.upper",
            "cap.cotton.entry",
            "jersey.thermal.mid",
            "shorts.tights.mid",
            "socks.tall.entry",
            "gloves.gel.entry",
        ] {
            let b = s(id);
            assert!(b.is_none(), "{id}: comfort items have no effect: {b:?}");
            assert_eq!(b.line(), "no effect on the speed");
        }
        // Light helmet: weight only, its climb gain first.
        let light = s("helmet.light.top");
        assert!(!light.aero && light.climb > light.flat && light.climb > 0.0);
        assert!(light.line().starts_with("−65 g: +"), "{}", light.line());
        // Race shoes: lighter and a little stiffer.
        let shoes = s("shoes.race.top");
        assert!(shoes.flat > 0.0 && shoes.climb > shoes.flat);
        // The best kit alone: about a third of the flat cap.
        let kit = best_kit(t(), ProfileId::Road);
        assert!(kit.contains(&"helmet.tt.top".to_string()), "{kit:?}");
        assert!(
            !kit.iter().any(|k| k.starts_with("shorts.")),
            "covered by the skinsuit: {kit:?}"
        );
        let b = build(t(), ProfileId::Road, &kit);
        assert!(
            (0.004..0.0075).contains(&b.flat_gain),
            "best kit {:.2} %",
            b.flat_gain * 100.0
        );
        // Unknown kit ids and base items count as the base kit.
        assert!(
            build(
                t(),
                ProfileId::Road,
                &ids(&["helmet.road.base", "helmet.rocket"])
            )
            .is_stock()
        );
    }

    /// The helmets' looks (spec §2.6, v3.40: sculpted shells, vents, the
    /// TT helmet's tail and visor) never change the physics: a helmet's
    /// build is its catalogue entry alone – the drag area by its `aero`
    /// steps, the mass by its weight against the base helmet – on every
    /// bike, and nothing else moves.
    #[test]
    fn helmet_looks_leave_the_physics_alone() {
        let base = i64::from(t().get("helmet.road.base").unwrap().weight_g);
        for id in ["helmet.light.top", "helmet.aero-road.top", "helmet.tt.top"] {
            let p = t().get(id).unwrap();
            for profile in ProfileId::ALL {
                let stock = Build::stock(profile).raw;
                let b = build(t(), profile, &ids(&[id])).raw;
                let cda = stock.cda_m2 - f64::from(p.aero) * KIT_AERO_STEP_M2;
                assert!((b.cda_m2 - cda).abs() < 1e-12, "{id} on {profile:?}");
                let kg = (i64::from(p.weight_g) - base) as f64 / 1000.0;
                assert!(
                    (b.bike_mass_kg - stock.bike_mass_kg - kg).abs() < 1e-9,
                    "{id} on {profile:?}"
                );
                assert_eq!(b.crr, stock.crr, "{id}");
                assert_eq!(b.drivetrain_efficiency, stock.drivetrain_efficiency, "{id}");
            }
        }
    }

    /// The red fedora and the Christmas hat (spec 4C *Free kit items*)
    /// are looks: on every bike
    /// its build has the base helmet's physics – no aero step, the base
    /// helmet's weight – and its score over the standard item is nil.
    #[test]
    fn the_free_hats_change_nothing_in_the_physics() {
        for id in ["helmet.red-fedora.entry", "helmet.christmas-hat.entry"] {
            the_hat_changes_nothing(id);
        }
    }

    /// The cycling glasses (spec 4C *Cycling glasses*) are looks too, and
    /// their weight does not count.
    #[test]
    fn the_glasses_change_nothing_in_the_physics() {
        let ids: Vec<String> = t()
            .parts()
            .iter()
            .filter(|p| p.slot == "glasses" || p.slot == "lens")
            .map(|p| p.id.clone())
            .collect();
        assert_eq!(ids.len(), 10);
        for id in &ids {
            the_hat_changes_nothing(id);
        }
    }

    fn the_hat_changes_nothing(id: &str) {
        let p = t().get(id).expect("in the catalogue");
        assert_eq!(p.aero, 0);
        assert_eq!(p.efficiency, 0);
        for profile in ProfileId::ALL {
            let stock = Build::stock(profile);
            let b = build(t(), profile, &ids(&[id]));
            assert_eq!(b.params.cda_m2, stock.params.cda_m2, "{profile:?}");
            assert_eq!(b.params, stock.params, "{profile:?}");
            assert!(b.flat_gain.abs() < 1e-12 && b.climb_gain.abs() < 1e-12);
        }
    }

    /// A skinsuit covers the bib shorts: aero bibs under it do not count.
    #[test]
    fn a_skinsuit_covers_the_shorts() {
        let suit = build(t(), ProfileId::Road, &ids(&["jersey.skinsuit.top"]));
        let both = build(
            t(),
            ProfileId::Road,
            &ids(&["jersey.skinsuit.top", "shorts.aero.upper"]),
        );
        assert_eq!(both.parts, vec!["jersey.skinsuit.top".to_string()]);
        assert_eq!(suit.params, both.params);
    }

    /// Bike and kit share the same caps (spec 4C), at every reference
    /// power (v3.05): the best bike plus the best kit stays within +1.5 %
    /// on the flat and +2.5 % at 6 %, at 150, 250 and 400 W.
    #[test]
    fn bike_and_kit_share_the_caps_at_every_reference_power() {
        for profile in ProfileId::ALL {
            let mut all = best_parts(profile);
            all.extend(best_kit(t(), profile));
            let b = build(t(), profile, &all);
            let base = RiderProfile::curated(profile, REFERENCE_RIDER_KG);
            let p = b.rider_profile(REFERENCE_RIDER_KG);
            for w in REFERENCE_POWERS_W {
                let (flat, climb) = gains_at_power(&base, &p, w);
                assert!(flat <= FLAT_CAP + 1e-9, "{profile:?} {w} W: {flat}");
                assert!(climb <= CLIMB_CAP + 1e-9, "{profile:?} {w} W: {climb}");
            }
            let bike = build(t(), profile, &best_parts(profile));
            assert!(
                b.flat_gain >= bike.flat_gain - 1e-9,
                "kit never makes it slower"
            );
        }
        // The aero road bike's best build is on the flat cap already: the
        // kit adds nothing past it.
        let mut aero = best_parts(ProfileId::RoadAero);
        let bike = build(t(), ProfileId::RoadAero, &aero);
        aero.extend(best_kit(t(), ProfileId::RoadAero));
        let with_kit = build(t(), ProfileId::RoadAero, &aero);
        assert!(with_kit.capped() && with_kit.flat_gain <= FLAT_CAP + 1e-9);
        assert!(with_kit.flat_gain - bike.flat_gain < 0.003);
    }

    /// Kit counts in Open only; Profile and Equal make it cosmetic.
    #[test]
    fn kit_counts_only_in_open_mode() {
        let base = RiderProfile::curated(ProfileId::TimeTrial, 70.0);
        let b = build(
            t(),
            ProfileId::TimeTrial,
            &ids(&["helmet.tt.top", "jersey.skinsuit.top"]),
        );
        assert!(effective(PhysicsMode::Open, &base, Some(&b)).cda_m2 < base.cda_m2);
        assert_eq!(effective(PhysicsMode::Profile, &base, Some(&b)), base);
        assert_eq!(
            effective(PhysicsMode::Equal, &base, Some(&b)),
            RiderProfile::curated(EQUAL_PROFILE, 70.0)
        );
        // Kit weight counts for helmets and shoes only, after the floor.
        let heavy = build(t(), ProfileId::Road, &ids(&["shorts.tights.mid"]));
        assert!(heavy.is_stock() || heavy.params == Build::stock(ProfileId::Road).params);
        let tt = build(
            t(),
            ProfileId::RoadClimbing,
            &ids(&["helmet.tt.top", "frame.road-climbing.top"]),
        );
        assert!((tt.kit_mass_kg - 0.1).abs() < 1e-9 && tt.mass_floored);
        assert!(tt.params.bike_mass_kg > MIN_BIKE_MASS_KG);
    }

    /// The bike-part cards (W3) by speed too: deep wheels in watts, a
    /// light seat post by its climb.
    #[test]
    fn benefit_lines_for_bike_parts() {
        let wheels = score(t(), ProfileId::Road, "wheels.road-carbon.top").unwrap();
        assert!(wheels.aero && wheels.watts[2] > wheels.watts[0] * 4.0);
        let line = wheels.line();
        assert!(
            line.contains("W @25") && line.contains("W @45 km/h"),
            "{line}"
        );
        let post = score(t(), ProfileId::Road, "seatpost.carbon").unwrap();
        assert!(!post.aero);
        assert!(post.line().contains(" at 6 %, "), "{}", post.line());
        assert_eq!(score(t(), ProfileId::Road, "frame.mtb.upper"), None);
    }
}

#[cfg(test)]
mod tile_tests {
    //! The bike stand's tile gains (spec §14 Phase 4, 4G *Tiles*).
    use super::*;

    fn t() -> &'static PartTable {
        PartTable::shipped()
    }

    fn gain(profile: ProfileId, others: &[String], id: &str) -> PartGain {
        part_gain(t(), profile, others, id).unwrap_or_else(|| panic!("{id}"))
    }

    /// The two reference cases (250 W, 75 kg, steady state): on a stock
    /// bike the tile equals the part's own score against the base part.
    #[test]
    fn a_tile_on_a_stock_bike_is_the_score_on_the_flat_and_the_climb() {
        for id in [
            "tyres.road.race",
            "wheels.road-carbon.top",
            "seatpost.carbon",
            "groupset.road-electronic.top",
            "bag.top_tube",
        ] {
            let g = gain(ProfileId::Road, &[], id);
            let s = score(t(), ProfileId::Road, id).unwrap();
            assert!((g.flat - s.flat).abs() < 1e-12, "{id}");
            assert!((g.climb - s.climb).abs() < 1e-12, "{id}");
            assert!(!g.capped, "{id}");
            // The flat at 0 %, the climb at 6 %: two different numbers.
            assert!((g.flat - g.climb).abs() > 1e-5, "{id}: {g:?}");
        }
    }

    /// Signs per part class: aero parts gain most on the flat, light
    /// parts on the climb, a drag-adding bag loses on both, base parts are
    /// zero.
    #[test]
    fn signs_per_part_class() {
        let road = ProfileId::Road;
        // Aero wheels (aero +1 and 650 g lighter): faster on both.
        let w = gain(road, &[], "wheels.road-carbon.top");
        assert!(w.flat > 0.0 && w.climb > 0.0, "{w:?}");
        assert_eq!(w.mass_g, 1350 - 2000);
        // The integrated cockpit (aero +1, 170 g lighter): mostly flat.
        let c = gain(road, &[], "cockpit.road.integrated");
        assert!(c.flat > c.climb && c.climb > 0.0, "{c:?}");
        // A light seat post (60 g, no aero): mostly the climb.
        let p = gain(road, &[], "seatpost.carbon");
        assert!(p.climb > p.flat && p.flat >= 0.0, "{p:?}");
        assert_eq!(p.mass_g, -60);
        // Race tyres: rolling −2 and lighter – faster on both.
        let ty = gain(road, &[], "tyres.road.race");
        assert!(ty.flat > 0.0 && ty.climb > 0.0, "{ty:?}");
        // Training tyres roll worse: slower on the flat.
        let tr = gain(road, &[], "tyres.road.training");
        assert!(tr.flat < 0.0, "{tr:?}");
        // The top-tube bag: drag and weight – slower everywhere.
        let b = gain(road, &[], "bag.top_tube");
        assert!(b.flat < 0.0 && b.climb < 0.0, "{b:?}");
        assert_eq!(b.grams(), "+150 g");
        // A base part against itself: nothing.
        let base = gain(road, &[], "wheels.road.base");
        assert!(base.is_none() && base.mass_g == 0, "{base:?}");
        assert_eq!(base.line(), "±0.0 % flat · ±0.0 % climb");
        // A part of another bike type has no tile.
        assert_eq!(part_gain(t(), road, &[], "tyres.mtb.xc"), None);
        assert_eq!(part_gain(t(), road, &[], "no.such.part"), None);
    }

    /// The tile replaces its slot: a part already on the bike is measured
    /// against the base part, not against itself, and the other parts
    /// stay.
    #[test]
    fn the_tile_replaces_its_slot_and_keeps_the_rest() {
        let road = ProfileId::Road;
        let fitted = vec![
            "wheels.road-carbon.mid".to_string(),
            "tyres.road.performance".to_string(),
        ];
        let (without, with) = tile_ids(t(), &fitted, "wheels.road-carbon.top").unwrap();
        assert_eq!(without, vec!["tyres.road.performance".to_string()]);
        assert_eq!(
            with,
            vec![
                "tyres.road.performance".to_string(),
                "wheels.road-carbon.top".to_string()
            ]
        );
        let on = gain(road, &fitted, "wheels.road-carbon.mid");
        let alone = gain(road, &[], "wheels.road-carbon.mid");
        assert!(
            on.flat > 0.0 && (on.flat - alone.flat).abs() < 0.002,
            "{on:?}"
        );
    }

    /// Within the caps: on a bike that is already at the cap the tile
    /// shows what the rider really gets – less than the part alone – and
    /// says so.
    #[test]
    fn the_caps_limit_the_tile_and_it_says_so() {
        let aero = ProfileId::RoadAero;
        let best = best_parts(t(), aero);
        assert!(build(t(), aero, &best).capped());
        let g = gain(aero, &best, "wheels.road-carbon.top");
        assert!(g.capped, "{g:?}");
        assert!(g.uncapped_flat > g.flat + 1e-4, "{g:?}");
        assert!(g.flat >= 0.0);
        assert!(g.line().ends_with(" · capped"), "{}", g.line());
        // The whole build never passes the cap whatever the tile.
        let (_, with) = tile_ids(t(), &best, "wheels.road-carbon.top").unwrap();
        assert!(build(t(), aero, &with).flat_gain <= FLAT_CAP + 1e-9);
        // On a stock bike the same wheels are not capped.
        assert!(!gain(aero, &[], "wheels.road-carbon.top").capped);
    }

    /// On the mass floor a lighter part's weight does not count.
    #[test]
    fn the_mass_floor_is_marked() {
        let climbing = ProfileId::RoadClimbing;
        let best = best_parts(t(), climbing);
        let g = gain(climbing, &best, "saddle.road.top");
        assert!(g.floored, "{g:?}");
        assert!(g.mass_g < 0);
        assert!(g.climb.abs() < 1e-4, "{g:?}");
        assert!(!gain(ProfileId::Road, &[], "saddle.road.top").floored);
    }

    #[test]
    fn the_lines() {
        assert_eq!(gain_pair(0.0081, -0.0024), "+0.8 % flat · −0.2 % climb");
        assert_eq!(gain_pair(0.0, 0.0151), "±0.0 % flat · +1.5 % climb");
        let g = PartGain {
            mass_g: -240,
            ..Default::default()
        };
        assert_eq!(g.grams(), "−240 g");
        assert_eq!(
            PartGain {
                mass_g: 0,
                ..Default::default()
            }
            .grams(),
            "same weight"
        );
    }
}

/// The caps per kind (spec 4G *Caps*, Phase 4 Q27 (b)).
#[cfg(test)]
mod kind_cap_tests {
    use super::*;

    fn t() -> &'static PartTable {
        PartTable::shipped()
    }

    /// What `kind` alone gives on `b` at `power_w`: (flat, climb).
    fn kind_gains(b: &Build, kind: Kind, power_w: f64) -> (f64, f64) {
        let base = BuildParams::of(b.profile);
        let reference = base.rider_profile(b.profile, REFERENCE_RIDER_KG);
        let p = kind
            .with(&base, &b.params)
            .rider_profile(b.profile, REFERENCE_RIDER_KG);
        gains_at_power(&reference, &p, power_w)
    }

    /// The whole build at `power_w` against the profile: (flat, climb).
    fn total_gains(b: &Build, power_w: f64) -> (f64, f64) {
        let reference = RiderProfile::curated(b.profile, REFERENCE_RIDER_KG);
        gains_at_power(&reference, &b.rider_profile(REFERENCE_RIDER_KG), power_w)
    }

    /// The catalogue's parts of `slot` that fit `profile`.
    fn slot_parts(profile: ProfileId, slot: &str) -> Vec<&'static PartPhysics> {
        t().parts()
            .iter()
            .filter(|p| p.slot == slot && p.fits(profile))
            .collect()
    }

    fn slots() -> Vec<&'static str> {
        t().slots()
    }

    /// Builds to sweep for `profile`: the stock bike, the best bike, the
    /// best bike with the best kit, that with each slot left to its base
    /// part, and 120 builds with a pseudo-random part (or none) in every
    /// slot (a fixed seed: the same every run).
    fn builds(profile: ProfileId) -> Vec<Vec<String>> {
        let best = best_parts(t(), profile);
        let mut kit = best.clone();
        kit.extend(best_kit(t(), profile));
        let mut out = vec![Vec::new(), best, kit.clone()];
        for i in 0..kit.len() {
            let mut b = kit.clone();
            b.remove(i);
            out.push(b);
        }
        let mut seed: u64 = 0x5eed_0c37 ^ profile.id().len() as u64;
        let mut next = move || {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as usize
        };
        for _ in 0..120 {
            let mut b = Vec::new();
            for slot in slots() {
                let parts = slot_parts(profile, slot);
                let pick = next() % (parts.len() + 1);
                if let Some(p) = parts.get(pick) {
                    b.push(p.id.clone());
                }
            }
            out.push(b);
        }
        out
    }

    /// `a` is at least as good as `b` in every way that counts: no
    /// heavier (where the weight counts), rolls no worse, no more drag, no
    /// less efficient.
    fn better_in_every_way(a: &PartPhysics, b: &PartPhysics) -> bool {
        let weight_counts = !a.is_kit() || KIT_WEIGHT_SLOTS.contains(&a.slot.as_str());
        (!weight_counts || a.weight_g <= b.weight_g)
            && a.rolling <= b.rolling
            && a.aero >= b.aero
            && a.efficiency >= b.efficiency
    }

    /// The shares add up to the old limits, each within them.
    #[test]
    fn the_budgets_add_up_to_the_caps() {
        let flat: f64 = Kind::ALL.iter().map(|k| k.budget().0).sum();
        let climb: f64 = Kind::ALL.iter().map(|k| k.budget().1).sum();
        assert!((flat - FLAT_CAP).abs() < 1e-12, "{flat}");
        assert!((climb - CLIMB_CAP).abs() < 1e-12, "{climb}");
        for k in Kind::ALL {
            let (f, c) = k.budget();
            assert!(f > 0.0 && f < FLAT_CAP && c > 0.0 && c < CLIMB_CAP, "{k:?}");
        }
    }

    /// No part that is better in every way than the slot's base part shows
    /// a loss on any bike, whatever else is fitted (the bug of Q27: the
    /// race tyres on the upgraded aero road bike read "−0.1 % flat · −0.2 %
    /// climb · capped"); and of two parts of a slot, the one better in
    /// every way never shows less.
    #[test]
    fn no_part_better_in_every_way_shows_a_loss() {
        let mut checked = 0;
        for profile in ProfileId::ALL {
            for others in builds(profile) {
                for slot in slots() {
                    let Some(base) = t().base(slot, profile) else {
                        continue;
                    };
                    let gains: Vec<(&PartPhysics, PartGain)> = slot_parts(profile, slot)
                        .into_iter()
                        .filter_map(|p| Some((p, part_gain(t(), profile, &others, &p.id)?)))
                        .collect();
                    for (p, g) in &gains {
                        if better_in_every_way(p, base) {
                            assert!(
                                g.flat >= -1e-9 && g.climb >= -1e-9,
                                "{profile:?} {} on {others:?}: {g:?}",
                                p.id
                            );
                            checked += 1;
                        }
                        for (q, h) in &gains {
                            if better_in_every_way(p, q) {
                                assert!(
                                    g.flat >= h.flat - 1e-9 && g.climb >= h.climb - 1e-9,
                                    "{profile:?} {} vs {} on {others:?}: {g:?} {h:?}",
                                    p.id,
                                    q.id
                                );
                            }
                        }
                    }
                }
            }
        }
        assert!(checked > 1000, "{checked}");
    }

    /// Every kind stays within its budget and the whole build within the
    /// old limit (±1.5 % flat, ±2.5 % climb) at 150, 250 and 400 W, for
    /// every swept build.
    #[test]
    fn each_kind_within_its_budget_and_the_build_within_the_caps() {
        for profile in ProfileId::ALL {
            for parts in builds(profile) {
                let b = build(t(), profile, &parts);
                for w in REFERENCE_POWERS_W {
                    for kind in Kind::ALL {
                        let (fb, cb) = kind.budget();
                        let (f, c) = kind_gains(&b, kind, w);
                        assert!(
                            f.abs() <= fb + 1e-9 && c.abs() <= cb + 1e-9,
                            "{profile:?} {kind:?} {w} W {parts:?}: {f} {c}"
                        );
                    }
                    let (f, c) = total_gains(&b, w);
                    assert!(
                        f.abs() <= FLAT_CAP + 1e-9 && c.abs() <= CLIMB_CAP + 1e-9,
                        "{profile:?} {w} W {parts:?}: {f} {c}"
                    );
                }
            }
        }
    }

    /// The whole build stays within the old limit for any parts at all,
    /// not only the catalogue's: every kind pushed to its budget's edge
    /// (far beyond any part) in the same direction, on every profile, at
    /// every reference power.
    #[test]
    fn every_kind_at_its_budget_together_stays_within_the_caps() {
        for profile in ProfileId::ALL {
            let base = BuildParams::of(profile);
            for sign in [1.0, -1.0] {
                // Far beyond any build: a fifth of the Crr, half the CdA,
                // 6 kg off, a perfect drivetrain (and the other way).
                let far = BuildParams {
                    crr: base.crr * (1.0 - sign * 0.8),
                    cda_m2: base.cda_m2 * (1.0 - sign * 0.5),
                    bike_mass_kg: base.bike_mass_kg - sign * 6.0,
                    drivetrain_efficiency: if sign > 0.0 { 0.999 } else { 0.8 },
                };
                let mut params = base;
                for kind in Kind::ALL {
                    let t = kept_share(kind, profile, &base, &far);
                    assert!(t < 1.0, "{profile:?} {kind:?}: the edge is reached");
                    params = kind.with(&params, &base.lerp(&far, t));
                }
                let reference = base.rider_profile(profile, REFERENCE_RIDER_KG);
                let p = params.rider_profile(profile, REFERENCE_RIDER_KG);
                for w in REFERENCE_POWERS_W {
                    let (f, c) = gains_at_power(&reference, &p, w);
                    println!(
                        "{profile:?} {sign:+} {w} W: {:+.3} % / {:+.3} %",
                        f * 100.0,
                        c * 100.0
                    );
                    assert!(
                        f.abs() <= FLAT_CAP && c.abs() <= CLIMB_CAP,
                        "{profile:?} {sign} {w} W: {f} {c}"
                    );
                }
            }
        }
    }

    /// The bug of Q27: on the upgraded aero road bike of the screenshot
    /// `bike-stand-tiles-capped` (top aero frame, top carbon wheels, race
    /// tyres, top groupset, integrated cockpit) the race tyres' tile is a
    /// gain on the flat and on the climb, as much as without the aero
    /// parts.
    #[test]
    fn the_race_tyres_on_the_upgraded_aero_road_bike_gain() {
        let bike: Vec<String> = [
            "frame.road-aero.top",
            "wheels.road-carbon.top",
            "tyres.road.race",
            "groupset.road-electronic.top",
            "cockpit.road.integrated",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let b = build(t(), ProfileId::RoadAero, &bike);
        assert!(b.kind_capped(Kind::Aero), "{b:?}");
        let g = part_gain(t(), ProfileId::RoadAero, &bike, "tyres.road.race").unwrap();
        assert!(g.flat >= 0.0005 && g.climb >= 0.0005, "{g:?}");
        assert!(g.line().starts_with('+'), "{}", g.line());
        assert!(g.line().contains(" · +"), "{}", g.line());
        // Rolling is not cut: the tyres roll as well as on the stock bike
        // (their weight is under the mass floor on this bike).
        assert!(!b.kind_capped(Kind::Rolling), "{b:?}");
        let alone = part_gain(t(), ProfileId::RoadAero, &[], "tyres.road.race").unwrap();
        assert!(g.flat >= alone.flat - 0.001, "{g:?} {alone:?}");
        // The aero wheels' tile on that bike is still a gain.
        let w = part_gain(t(), ProfileId::RoadAero, &bike, "wheels.road-carbon.top").unwrap();
        assert!(w.flat > 0.0 && w.climb >= 0.0, "{w:?}");
    }

    /// Profile and Equal race modes ignore the parts, capped or not.
    #[test]
    fn race_modes_leave_the_parts_cosmetic() {
        for profile in ProfileId::ALL {
            let mut parts = best_parts(t(), profile);
            parts.extend(best_kit(t(), profile));
            let b = build(t(), profile, &parts);
            let base = RiderProfile::curated(profile, 81.0);
            assert_eq!(effective(PhysicsMode::Profile, &base, Some(&b)), base);
            assert_eq!(
                effective(PhysicsMode::Equal, &base, Some(&b)),
                RiderProfile::curated(EQUAL_PROFILE, 81.0)
            );
            assert_eq!(
                effective(PhysicsMode::Open, &base, Some(&b)),
                b.rider_profile(81.0)
            );
        }
    }
}
