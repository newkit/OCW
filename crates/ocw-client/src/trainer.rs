//! Trainer control loop of the client (spec §5.3): turns the road under the
//! rider (SIM) or a target power (ERG) into device commands. Pure and shared
//! by the desktop and the browser app (spec §14 Phase 10 B4); their Bevy
//! systems call [`TrainerControl::update`] every frame and
//! [`TrainerControl::set_profile`] with the physics the server rides
//! (the build's effect).

use ocw_core::RiderProfile;
use ocw_devices::{DeviceCommand, SimulationParameters};
use ocw_sim::RiderState;
use ocw_sim::trainer::{ErgController, ErgSettings, SimController, SimSettings, TrainerWind};
use ocw_world::Track;

/// How far ahead (in seconds of riding) SIM mode looks for the gradient.
pub const LOOK_AHEAD_S: f64 = 1.0;
/// Minimum look-ahead distance, so a slow rider still anticipates.
pub const MIN_LOOK_AHEAD_M: f64 = 5.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TrainerMode {
    /// No resistance control (free riding / power meter only).
    Off,
    /// Simulate the road (default).
    Sim,
    /// Hold a target power.
    Erg { target_w: f64 },
}

impl std::fmt::Display for TrainerMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Off => write!(f, "off"),
            Self::Sim => write!(f, "SIM"),
            Self::Erg { target_w } => write!(f, "ERG {target_w:.0} W"),
        }
    }
}

pub struct TrainerControl {
    mode: TrainerMode,
    profile: RiderProfile,
    sim: SimController,
    erg: ErgController,
    /// Last gradient sent in SIM mode (for the HUD).
    last_grade: Option<f64>,
    /// God mode (spec §14 Phase 13E): SIM simulates a flat asphalt road.
    flat: bool,
    /// Down after a crash (spec §14 Phase 12C): SIM flat and easy.
    down: bool,
    /// A soft bump's resistance pulse (Phase 12B): extra gradient until then.
    pulse: Option<(f64, f64)>,
    /// The tick of the last bump turned into a pulse ([`Self::follow`]).
    last_bump: Option<u64>,
    /// A bump over road damage (spec Phase 8 Q12): the rolling resistance
    /// × the factor until then.
    road_kick: Option<(f64, f64)>,
    /// The last road bump turned into a kick (its `seq`).
    last_road_bump: u64,
    /// The weather's wind on the trainer (spec §14 Phase 9, S6, Q5).
    wind: Option<TrainerWind>,
    /// The headwind last sent in SIM mode (for the HUD).
    last_wind: f64,
}

/// Phase 12 Q4 (decided by the user 2026-11-15: "pause the step until
/// you're riding again"): while the rider is down after a crash the
/// workout's step waits ([`ocw_sim::workout::WorkoutRun::set_down`]) and
/// no new ERG target is sent – the trainer keeps the last one, so the
/// step goes on at its power when the rider rides again.
pub const ERG_STEP_RUNS_WHILE_DOWN: bool = false;
/// A soft bump in SIM mode (spec §14 Phase 12B): the speed loss as a
/// brief gradient increase of this much per rad of wobble, for
/// [`BUMP_PULSE_S`] (ERG unchanged).
pub const BUMP_GRADE_PER_RAD: f64 = 0.6;
pub const BUMP_PULSE_S: f64 = 0.5;

/// Open question Q4 (spec §14 Phase 13H): while flying in god mode the
/// trainer simulates a flat road (lowest resistance; the proposal). ERG
/// keeps its target either way. `false` would keep the frozen road's
/// gradient instead.
pub const FLAT_WHILE_FLYING: bool = true;

impl TrainerControl {
    pub fn new(profile: RiderProfile) -> Self {
        Self {
            mode: TrainerMode::Sim,
            profile,
            sim: SimController::new(SimSettings::default(), &profile),
            erg: ErgController::new(ErgSettings::default()),
            last_grade: None,
            flat: false,
            down: false,
            pulse: None,
            last_bump: None,
            road_kick: None,
            last_road_bump: 0,
            wind: None,
            last_wind: 0.0,
        }
    }

    /// One frame of trainer control from the client at `now_s` (the
    /// desktop and the browser app alike): flying in god mode, the build
    /// in force, down after a crash, a soft bump's pulse, then
    /// [`update`](Self::update). Returns the command for the trainer(s).
    pub fn follow(&mut self, now_s: f64, c: &crate::client::ClientCore) -> Option<DeviceCommand> {
        let id = c.rider_id()?;
        self.set_flying(c.god().active());
        // SIM rides the build the server rides (its RiderBuild effect, §2.5).
        self.set_profile(c.effective_profile());
        // Collisions (spec §14 Phase 12): SIM flat while down after a
        // crash, a resistance pulse on a soft bump.
        // Stopped by the road after damage (a repair, a medical stop, spec
        // §14 Phase 12E): the same.
        self.set_down(c.own_crash(now_s).is_some() || c.damage_held());
        // The weather's wind while it affects the physics (S6, Q5).
        self.set_wind(c.trainer_wind(now_s));
        if let Some(b) = c.collision_state().bump(id)
            && self.last_bump != Some(b.tick)
        {
            self.bump(now_s, b.strength);
            self.last_bump = Some(b.tick);
        }
        // Over a pothole or a crack (spec Phase 8 Q12): a short kick.
        if let Some(seen) = c.road_bumps().last()
            && seen.seq != self.last_road_bump
        {
            self.road_bump(now_s, seen.bump.strength);
            self.last_road_bump = seen.seq;
        }
        self.update(now_s, c.track(), c.state(), c.cadence_rpm())
    }

    /// The weather's load in SIM mode (spec §14 Phase 9, S6, Q5; `None`:
    /// still air): the headwind goes to trainers that simulate wind, the
    /// others get it folded into the gradient.
    pub fn set_wind(&mut self, wind: Option<TrainerWind>) {
        self.wind = wind;
    }

    /// Down after a crash (spec §14 Phase 12C): SIM gets a flat road and
    /// the lowest resistance, so the legs keep spinning easily; ERG holds.
    pub fn set_down(&mut self, down: bool) {
        self.down = down;
    }

    /// Whether the rider is down after a crash (for the workout clock).
    pub fn is_down(&self) -> bool {
        self.down
    }

    /// A soft bump at `now_s` with wobble `strength` (rad): a short
    /// resistance pulse in SIM mode.
    pub fn bump(&mut self, now_s: f64, strength: f64) {
        self.pulse = Some((now_s + BUMP_PULSE_S, strength * BUMP_GRADE_PER_RAD));
    }

    /// A bump over road damage at `now_s` of `strength` (0 … 1, spec Phase
    /// 8 Q12): in SIM mode the rolling resistance ×
    /// [`crate::road_bumps::kick_factor`] for [`crate::road_bumps::KICK_S`]
    /// (ERG unchanged).
    pub fn road_bump(&mut self, now_s: f64, strength: f64) {
        self.road_kick = Some((
            now_s + crate::road_bumps::KICK_S,
            crate::road_bumps::kick_factor(strength),
        ));
    }

    /// Unicorn mode: flying (SIM: a flat road while [`FLAT_WHILE_FLYING`]).
    pub fn set_flying(&mut self, flying: bool) {
        self.flat = flying && FLAT_WHILE_FLYING;
    }

    pub fn mode(&self) -> TrainerMode {
        self.mode
    }

    /// The physics the rider rides with now (`ClientCore::effective_profile`:
    /// the profile with the build in force, as the server's `RiderBuild`
    /// says, spec §2.5): SIM sends its rolling and wind resistance and mass.
    pub fn set_profile(&mut self, profile: RiderProfile) {
        if profile != self.profile {
            self.profile = profile;
            self.sim.set_profile(&profile);
        }
    }

    pub fn profile(&self) -> RiderProfile {
        self.profile
    }

    /// Switches the mode; the new mode's first update is sent immediately.
    pub fn set_mode(&mut self, mode: TrainerMode) {
        let kind_changed = std::mem::discriminant(&mode) != std::mem::discriminant(&self.mode);
        self.mode = mode;
        if kind_changed {
            let settings = *self.sim.settings();
            self.sim = SimController::new(settings, &self.profile);
            self.erg = ErgController::new(ErgSettings::default());
            self.last_grade = None;
        }
    }

    /// The ride is over (back in the start room, spec 3.2.8): a flat road
    /// without wind instead of the last climb or target power, and the next
    /// ride's first update is sent at once. `None` where the app does not
    /// control the trainer.
    pub fn rest(&mut self) -> Option<DeviceCommand> {
        if self.mode == TrainerMode::Off {
            return None;
        }
        let settings = *self.sim.settings();
        let fresh = || SimController::new(settings, &self.profile);
        let rolling = self
            .profile
            .surface_factor(ocw_world::Surface::Asphalt.rolling_factor());
        let target = fresh().update_in(0.0, 0.0, 0.0, rolling, None, 0.0);
        self.sim = fresh();
        self.erg = ErgController::new(ErgSettings::default());
        self.last_grade = None;
        self.last_wind = 0.0;
        self.flat = false;
        self.down = false;
        self.pulse = None;
        self.road_kick = None;
        self.last_bump = None;
        self.last_road_bump = 0;
        self.wind = None;
        target.map(|t| {
            DeviceCommand::SetSimulation(SimulationParameters {
                grade: t.grade,
                wind_speed_mps: t.wind_speed_mps,
                crr: t.crr,
                cw_kg_per_m: t.cw_kg_per_m,
                mass_kg: self.profile.rider_mass_kg + self.profile.bike_mass_kg,
                wind_grade: t.wind_grade,
            })
        })
    }

    pub fn difficulty(&self) -> f64 {
        self.sim.settings().difficulty
    }

    /// Trainer difficulty 0.0–1.0 (spec §5.3).
    pub fn set_difficulty(&mut self, difficulty: f64) {
        let settings = SimSettings {
            difficulty: difficulty.clamp(0.0, 1.0),
            ..*self.sim.settings()
        };
        self.sim.set_settings(settings);
    }

    /// Advances to `now_s`; returns a command when one should be sent.
    pub fn update(
        &mut self,
        now_s: f64,
        route: &dyn Track,
        rider: RiderState,
        cadence_rpm: Option<f64>,
    ) -> Option<DeviceCommand> {
        match self.mode {
            TrainerMode::Off => None,
            TrainerMode::Sim => {
                let ahead_m = (rider.speed * LOOK_AHEAD_S).max(MIN_LOOK_AHEAD_M);
                let (here, ahead, surface, extra_rolling) = if self.flat || self.down {
                    (0.0, 0.0, ocw_world::Surface::Asphalt, 0.0)
                } else {
                    (
                        route.sample(rider.distance).grade,
                        route.sample(rider.distance + ahead_m).grade,
                        ocw_sim::ride::surface(route, &rider),
                        // A damaged road rolls harder (spec Phase 8 Q12).
                        ocw_sim::road_feel::rolling_extra_at(route, &rider),
                    )
                };
                let kick = match self.road_kick {
                    Some((until, f)) if now_s < until && !self.flat && !self.down => f,
                    _ => 1.0,
                };
                // This bike's share of the surface's rolling resistance (§2.5).
                let rolling = self
                    .profile
                    .surface_factor(surface.rolling_factor() * (1.0 + extra_rolling) * kick);
                let extra = match self.pulse {
                    Some((until, g)) if now_s < until && !self.down => g,
                    _ => 0.0,
                };
                // Flying or down: no wind either.
                let wind = self.wind.filter(|_| !self.flat && !self.down);
                let target = self.sim.update_in(
                    now_s,
                    here + extra,
                    ahead + extra,
                    rolling,
                    wind,
                    rider.speed,
                )?;
                self.last_grade = Some(target.grade);
                self.last_wind = target.wind_speed_mps;
                Some(DeviceCommand::SetSimulation(SimulationParameters {
                    grade: target.grade,
                    wind_speed_mps: target.wind_speed_mps,
                    crr: target.crr,
                    cw_kg_per_m: target.cw_kg_per_m,
                    mass_kg: self.profile.rider_mass_kg + self.profile.bike_mass_kg,
                    wind_grade: target.wind_grade,
                }))
            }
            // Q4 the other way: the step waits while the rider is down.
            TrainerMode::Erg { .. } if self.down && !ERG_STEP_RUNS_WHILE_DOWN => None,
            TrainerMode::Erg { target_w } => self
                .erg
                .update(now_s, target_w, cadence_rpm)
                .map(DeviceCommand::SetTargetPower),
        }
    }

    /// One line for the HUD.
    pub fn status(&self) -> String {
        match (self.mode, self.last_grade) {
            (TrainerMode::Sim, Some(g)) if self.last_wind != 0.0 => format!(
                "trainer SIM {:+.1} %, wind {:+.1} m/s (difficulty {:.0} %)",
                g * 100.0,
                self.last_wind,
                self.difficulty() * 100.0
            ),
            (TrainerMode::Sim, Some(g)) => format!(
                "trainer SIM {:+.1} % (difficulty {:.0} %)",
                g * 100.0,
                self.difficulty() * 100.0
            ),
            (mode, _) => format!("trainer {mode}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_world::Route;

    /// 100 m flat, then a 6 % climb (constant from 200 m on; the gradient
    /// is interpolated between route points).
    fn route() -> Route {
        Route::from_points(
            "c",
            "Climb",
            vec![
                [0.0, 0.0, 0.0],
                [100.0, 0.0, 0.0],
                [200.0, 6.0, 0.0],
                [1100.0, 60.0, 0.0],
            ],
            false,
            6.0,
        )
        .unwrap()
    }

    fn at(distance: f64, speed: f64) -> RiderState {
        RiderState {
            distance,
            speed,
            lateral_offset: 0.0,
            ..Default::default()
        }
    }

    #[test]
    fn sim_mode_sends_the_scaled_road_gradient() {
        let mut t = TrainerControl::new(RiderProfile::default());
        assert_eq!(t.mode(), TrainerMode::Sim);
        let Some(DeviceCommand::SetSimulation(p)) =
            t.update(0.0, &route(), at(500.0, 8.0), Some(90.0))
        else {
            panic!("expected a SIM command");
        };
        // 6 % at 50 % difficulty.
        assert!((p.grade - 0.03).abs() < 1e-9, "{}", p.grade);
        assert_eq!(p.crr, RiderProfile::default().crr);
        assert!(t.status().contains("+3.0 %"));
        // Rate limited and at most 2 Hz: nothing new 0.1 s later.
        assert_eq!(t.update(0.1, &route(), at(500.8, 8.0), Some(90.0)), None);
    }

    /// Back in the start room (spec 3.2.8): a flat road instead of the last
    /// climb or target power, and the next ride's load comes at once.
    #[test]
    fn at_rest_the_trainer_is_flat_and_the_next_ride_starts_afresh() {
        let mut t = TrainerControl::new(RiderProfile::default());
        let grade = |c: Option<DeviceCommand>| match c {
            Some(DeviceCommand::SetSimulation(p)) => p.grade,
            c => panic!("expected a SIM command, not {c:?}"),
        };
        assert!(grade(t.update(0.0, &route(), at(500.0, 8.0), None)) > 0.02);
        t.set_down(true);
        assert_eq!(grade(t.rest()), 0.0);
        assert!(!t.is_down());
        assert!(grade(t.update(0.1, &route(), at(500.0, 8.0), None)) > 0.02);
        t.set_mode(TrainerMode::Erg { target_w: 250.0 });
        assert!(
            t.update(1.0, &route(), at(500.0, 8.0), Some(90.0))
                .is_some()
        );
        assert_eq!(grade(t.rest()), 0.0, "no target power in the room");
        t.set_mode(TrainerMode::Off);
        assert_eq!(t.rest(), None, "not controlled");
    }

    /// Spec §14 Phase 9, S6 / Q5: while the weather affects the physics,
    /// SIM sends the headwind and the folded gradient (for trainers
    /// without wind); the road's gradient stays; flying, no wind.
    #[test]
    fn sim_sends_the_weathers_wind() {
        let mut t = TrainerControl::new(RiderProfile::default());
        t.set_wind(Some(TrainerWind {
            head_mps: 6.0,
            air_density: 1.2,
        }));
        let Some(DeviceCommand::SetSimulation(p)) =
            t.update(0.0, &route(), at(500.0, 8.0), Some(90.0))
        else {
            panic!("expected a SIM command");
        };
        assert!((p.grade - 0.03).abs() < 1e-9, "{}", p.grade);
        assert_eq!(p.wind_speed_mps, 6.0);
        assert!(p.wind_grade > p.grade + 0.01, "{p:?}");
        assert_eq!(p.load(true), (p.grade, 6.0));
        assert_eq!(p.load(false), (p.wind_grade, 0.0));
        assert!(t.status().contains("wind +6.0 m/s"), "{}", t.status());
        // God mode: a flat road in still air.
        t.set_flying(true);
        let Some(DeviceCommand::SetSimulation(p)) =
            t.update(1.0, &route(), at(510.0, 8.0), Some(90.0))
        else {
            panic!("expected a SIM command");
        };
        assert_eq!((p.wind_speed_mps, p.wind_grade), (0.0, p.grade));
    }

    /// The active rider's weight plus the bike is the SIM mass (spec §3.2.1).
    #[test]
    fn sim_mass_is_the_rider_profile_weight() {
        let mut t = TrainerControl::new(RiderProfile::for_rider_weight(64.0));
        let Some(DeviceCommand::SetSimulation(p)) = t.update(0.0, &route(), at(10.0, 8.0), None)
        else {
            panic!("expected a SIM command");
        };
        assert_eq!(p.mass_kg, 72.0);
    }

    /// The build in force (the server's `RiderBuild` effect, spec §2.5)
    /// reaches the trainer: its Crr, wind resistance and mass.
    #[test]
    fn sim_follows_the_build_in_force() {
        let stock = RiderProfile::default();
        let mut t = TrainerControl::new(stock);
        let Some(DeviceCommand::SetSimulation(first)) =
            t.update(0.0, &route(), at(10.0, 8.0), None)
        else {
            panic!("expected a SIM command");
        };
        let built = RiderProfile {
            cda_m2: stock.cda_m2 * 0.92,
            crr: stock.crr * 0.85,
            bike_mass_kg: stock.bike_mass_kg - 0.6,
            ..stock
        };
        t.set_profile(built);
        assert_eq!(t.profile(), built);
        let Some(DeviceCommand::SetSimulation(p)) = t.update(1.0, &route(), at(18.0, 8.0), None)
        else {
            panic!("the new coefficients are sent");
        };
        assert!((p.crr - built.crr).abs() < 1e-12);
        assert!((p.cw_kg_per_m / first.cw_kg_per_m - 0.92).abs() < 1e-9);
        assert!((p.mass_kg - (first.mass_kg - 0.6)).abs() < 1e-9);
    }

    /// The trainer gets the bike's own rolling resistance on gravel (§2.5):
    /// the mountain bike's wide tyres feel less of it than the road bike.
    #[test]
    fn sim_crr_follows_the_bike_profile_on_gravel() {
        let gravel = route().with_surfaces(vec![(0.0, 1000.0, ocw_world::Surface::Gravel)]);
        let crr = |profile| {
            let mut t = TrainerControl::new(profile);
            match t.update(0.0, &gravel, at(10.0, 8.0), None) {
                Some(DeviceCommand::SetSimulation(p)) => p.crr,
                other => panic!("expected a SIM command, got {other:?}"),
            }
        };
        let road = crr(RiderProfile::default());
        assert!((road - 0.004 * 2.5).abs() < 1e-9, "{road}");
        let mtb = crr(RiderProfile::curated(ocw_core::ProfileId::Mountain, 75.0));
        assert!(mtb < road, "{mtb} vs {road}");
    }

    /// Spec Phase 8 Q12: a damaged road rolls harder on the trainer too,
    /// and a bump over a pothole is a short kick (SIM only; nothing on a
    /// good road).
    #[test]
    fn bad_roads_roll_harder_and_potholes_kick() {
        use ocw_world::graph::RoadClass;
        use ocw_world::road_condition::Smoothness;
        use ocw_world::road_feel::fixture;
        let crr = |t: &mut TrainerControl, now: f64, track: &dyn Track| match t.update(
            now,
            track,
            RiderState {
                distance: 300.0,
                speed: 8.0,
                lateral_offset: -1.0,
                ..Default::default()
            },
            None,
        ) {
            Some(DeviceCommand::SetSimulation(p)) => Some(p.crr),
            None => None,
            other => panic!("expected a SIM command, got {other:?}"),
        };
        let path = |sm| {
            let net = fixture::network(RoadClass::Residential, sm, 6.0, 980.0);
            ocw_world::RidePath::start(net, 0, 0.0, true, 0.0, 0)
        };
        let base = RiderProfile::default().crr;
        for (sm, extra) in [
            (None, 0.0),
            (Some(Smoothness::Good), 0.0),
            (Some(Smoothness::Bad), 0.15),
            (Some(Smoothness::Horrible), 0.5),
        ] {
            let mut t = TrainerControl::new(RiderProfile::default());
            let c = crr(&mut t, 0.0, &path(sm)).unwrap();
            assert!((c - base * (1.0 + extra)).abs() < 1e-9, "{sm:?}: {c}");
        }
        // The kick: × (1 + 4 · strength) for 0.6 s, sent at the next
        // update; then back.
        let good = path(Some(Smoothness::Good));
        let mut t = TrainerControl::new(RiderProfile::default());
        assert_eq!(crr(&mut t, 0.0, &good), Some(base));
        t.road_bump(1.0, 0.8);
        let kicked = crr(&mut t, 1.0, &good).unwrap();
        assert!((kicked - base * 4.2).abs() < 1e-9, "{kicked}");
        assert_eq!(crr(&mut t, 1.7, &good), Some(base));
        // ERG holds its power.
        t.set_mode(TrainerMode::Erg { target_w: 200.0 });
        t.road_bump(3.0, 0.8);
        assert!(!matches!(
            t.update(3.0, &good, at(300.0, 8.0), Some(90.0)),
            Some(DeviceCommand::SetSimulation(_))
        ));
    }

    #[test]
    fn sim_looks_ahead_before_the_climb() {
        let mut t = TrainerControl::new(RiderProfile::default());
        t.set_difficulty(1.0);
        // 95 m: still flat here, the climb starts 5 m ahead (at 10 m/s, 10 m look-ahead).
        let Some(DeviceCommand::SetSimulation(p)) = t.update(0.0, &route(), at(95.0, 10.0), None)
        else {
            panic!("expected a SIM command");
        };
        assert!(p.grade > 0.0);
    }

    /// Down after a crash (spec §14 Phase 12C): SIM a flat road, ERG sends
    /// no new target while the step waits (Q4, [`ERG_STEP_RUNS_WHILE_DOWN`]);
    /// a soft bump
    /// is a short resistance pulse in SIM.
    #[test]
    fn down_after_a_crash_sim_is_flat_erg_holds_and_bumps_pulse() {
        let flat_route = || {
            Route::from_points(
                "f",
                "F",
                (0..=100).map(|i| [f64::from(i) * 10.0, 0.0, 0.0]).collect(),
                false,
                6.0,
            )
            .unwrap()
        };
        let mut t = TrainerControl::new(RiderProfile::default());
        t.set_difficulty(1.0);
        t.set_down(true);
        let Some(DeviceCommand::SetSimulation(p)) = t.update(0.0, &route(), at(500.0, 0.0), None)
        else {
            panic!("a SIM command")
        };
        assert_eq!(p.grade, 0.0, "flat while down on the climb");
        t.set_down(false);
        // A bump on a flat road: a brief climb, then flat again.
        t.bump(10.0, 0.08);
        let Some(DeviceCommand::SetSimulation(p)) =
            t.update(10.1, &flat_route(), at(500.0, 8.0), None)
        else {
            panic!("a SIM command")
        };
        assert!(p.grade > 0.03, "{}", p.grade);
        let pulse = p.grade;
        // After the pulse the gradient eases back towards flat.
        let Some(DeviceCommand::SetSimulation(p)) =
            t.update(12.0, &flat_route(), at(500.0, 8.0), None)
        else {
            panic!("a SIM command")
        };
        assert!(p.grade < pulse, "{} {pulse}", p.grade);
        const { assert!(!ERG_STEP_RUNS_WHILE_DOWN) };
        t.set_mode(TrainerMode::Erg { target_w: 200.0 });
        t.set_down(true);
        assert!(t.is_down());
        assert_eq!(
            t.update(20.0, &route(), at(500.0, 0.0), Some(90.0)),
            None,
            "the step waits: no new target while down"
        );
        t.set_down(false);
        assert_eq!(
            t.update(21.0, &route(), at(500.0, 0.0), Some(90.0)),
            Some(DeviceCommand::SetTargetPower(200.0))
        );
    }

    /// God mode (spec §14 Phase 13E): SIM rides a flat road while flying,
    /// whatever the road below; ERG keeps its target.
    #[test]
    fn flying_simulates_a_flat_road_and_erg_stays() {
        let mut t = TrainerControl::new(RiderProfile::default());
        t.set_flying(true);
        let Some(DeviceCommand::SetSimulation(p)) = t.update(0.0, &route(), at(500.0, 8.0), None)
        else {
            panic!("a SIM command")
        };
        assert_eq!(p.grade, 0.0);
        t.set_flying(false);
        let Some(DeviceCommand::SetSimulation(p)) = t.update(10.0, &route(), at(500.0, 8.0), None)
        else {
            panic!("a SIM command")
        };
        assert!(p.grade > 0.0, "the climb again: {}", p.grade);
        t.set_mode(TrainerMode::Erg { target_w: 180.0 });
        t.set_flying(true);
        assert_eq!(
            t.update(20.0, &route(), at(500.0, 8.0), Some(90.0)),
            Some(DeviceCommand::SetTargetPower(180.0))
        );
    }

    #[test]
    fn erg_and_off_modes() {
        let mut t = TrainerControl::new(RiderProfile::default());
        t.set_mode(TrainerMode::Erg { target_w: 220.0 });
        assert_eq!(
            t.update(0.0, &route(), at(10.0, 8.0), Some(90.0)),
            Some(DeviceCommand::SetTargetPower(220.0))
        );
        assert_eq!(t.status(), "trainer ERG 220 W");
        // A new target within ERG ramps (does not reset the controller).
        t.set_mode(TrainerMode::Erg { target_w: 300.0 });
        assert_eq!(
            t.update(1.0, &route(), at(18.0, 8.0), Some(90.0)),
            Some(DeviceCommand::SetTargetPower(270.0))
        );
        t.set_mode(TrainerMode::Off);
        assert_eq!(t.update(2.0, &route(), at(26.0, 8.0), Some(90.0)), None);
        assert_eq!(t.status(), "trainer off");
        // Back to SIM: sent immediately.
        t.set_mode(TrainerMode::Sim);
        assert!(t.update(2.1, &route(), at(27.0, 8.0), None).is_some());
    }

    #[test]
    fn difficulty_is_clamped() {
        let mut t = TrainerControl::new(RiderProfile::default());
        t.set_difficulty(2.0);
        assert_eq!(t.difficulty(), 1.0);
        t.set_difficulty(-1.0);
        assert_eq!(t.difficulty(), 0.0);
    }
}
