//! The client's side of damage (spec §14 Phase 12E / 12F, K4 / K5): the
//! switch in force (Welcome, Snapshot), every rider's damage from the
//! snapshots (server-authoritative, 2 Hz and on every change), the own
//! rider's effects for the prediction, the HUD widget with its hit
//! animation ("−12 % bike" for 2 s, the bar dropping, the icon flashing),
//! the damage dots of others, the visible damage, and the condition carried
//! over between rides (Phase 12 Q6: [`Carried`] with the healing over real
//! time; anonymous riders never keep it).

use std::collections::BTreeMap;

use ocw_core::RiderId;
use ocw_protocol::v1;
use ocw_render::damage_hud::{DamageWidgetView, MeterView, PartGroupView};
use ocw_sim::damage::{
    self, BENT_BAR_BELOW, BEYOND_REPAIR, BUCKLED_BELOW, BikeLevel, Damage, Effects, Injury,
    LIMITED_POWER, PARTS, Part, Status, StopKind, Visible, part_status,
};

/// The loss of a hit shows this long (s, 12F).
pub const LOSS_S: f64 = 2.0;
/// The bar drops over this long (s).
pub const DROP_S: f64 = 0.6;
/// The icon flashes this long (s).
pub const FLASH_S: f64 = 0.9;

/// The last hit of the own rider as the client saw it.
#[derive(Debug, Clone, Copy, PartialEq)]
struct SeenHit {
    tick: u64,
    at_s: f64,
    rider: f64,
    bike: f64,
    /// The parts it damaged ([`Part::bit`]).
    parts: u32,
}

/// The own rider's last hit as the widget animates it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RecentHit {
    /// Seconds since the client saw it.
    pub age_s: f64,
    /// What it took off (0–1).
    pub rider: f64,
    pub bike: f64,
    /// The parts it damaged ([`Part::bit`]).
    pub parts: u32,
}

/// Damage state of the client.
#[derive(Debug, Clone, Default)]
pub struct DamageClient {
    /// The units of the effects' lines.
    pub units: ocw_render::hud::Units,
    on: bool,
    riders: BTreeMap<RiderId, Damage>,
    hit: Option<SeenHit>,
}

impl DamageClient {
    /// Damage in force (the server says; only with collisions on).
    pub fn on(&self) -> bool {
        self.on
    }

    pub fn on_welcome(&mut self, w: &v1::Welcome) {
        self.on = w.damage;
        self.riders.clear();
        self.hit = None;
    }

    /// A snapshot: the switch and the damage of every rider in it (absent:
    /// as before); riders who left are forgotten.
    pub fn on_snapshot(&mut self, s: &v1::Snapshot, now_s: f64, own: Option<RiderId>) {
        self.on = s.damage;
        for u in &s.riders {
            let id = RiderId(u.rider_id);
            if let Some(d) = ocw_protocol::rider_damage(u) {
                if Some(id) == own
                    && let Some(h) = d.last_hit
                    && self.hit.is_none_or(|seen| seen.tick != h.tick)
                {
                    // A new hit: the first one seen after joining only if
                    // it is fresh (not the last ride's).
                    let fresh = self.riders.contains_key(&id) || h.tick + 50 >= s.server_tick;
                    if fresh {
                        self.hit = Some(SeenHit {
                            tick: h.tick,
                            at_s: now_s,
                            rider: h.rider,
                            bike: h.bike,
                            parts: h.parts,
                        });
                    } else {
                        self.hit = Some(SeenHit {
                            tick: h.tick,
                            at_s: f64::NEG_INFINITY,
                            rider: 0.0,
                            bike: 0.0,
                            parts: 0,
                        });
                    }
                }
                self.riders.insert(id, d);
            }
        }
        self.riders
            .retain(|id, _| s.riders.iter().any(|u| u.rider_id == id.0));
    }

    /// A rider's damage as last received.
    pub fn damage(&self, id: RiderId) -> Option<&Damage> {
        self.riders.get(&id)
    }

    /// The effects the server applies to rider `id` (the prediction rides
    /// the same); none with damage off.
    pub fn effects(&self, id: Option<RiderId>) -> Effects {
        match id.and_then(|i| self.riders.get(&i)) {
            Some(d) if self.on => d.effects(),
            _ => Effects::NONE,
        }
    }

    /// Stopped by the road (a repair, a medical stop, a spare bike): the
    /// prediction takes the server's state.
    pub fn held(&self, id: Option<RiderId>) -> bool {
        self.effects(id).held
    }

    /// What shows on rider `id`'s bike and body (`None`: nothing, or
    /// damage off).
    pub fn visible(&self, id: RiderId) -> Option<Visible> {
        let v = self.riders.get(&id).filter(|_| self.on)?.visible();
        v.any().then_some(v)
    }

    /// The damage dot of rider `id` in the standings (12F): amber when
    /// hurt or the bike damaged, red when badly injured or the bike
    /// broken; `None` when fine (or damage off).
    pub fn dot(&self, id: RiderId) -> Option<Status> {
        let d = self.riders.get(&id).filter(|_| self.on)?;
        dot(d)
    }

    /// The HUD widget of the own rider at client time `now_s` (12F);
    /// `None` with damage off or without an own rider. Always there while
    /// damage is on (the user, 2026-11-19): at 100 % before the server's
    /// first damage of the rider arrives (2 Hz).
    pub fn widget(&self, own: Option<RiderId>, now_s: f64) -> Option<DamageWidgetView> {
        if !self.on {
            return None;
        }
        let fresh = Damage::fresh();
        let d = self.riders.get(&own?).unwrap_or(&fresh);
        Some(widget(
            d,
            self.hit.map(|h| RecentHit {
                age_s: now_s - h.at_s,
                rider: h.rider,
                bike: h.bike,
                parts: h.parts,
            }),
            self.units,
        ))
    }

    /// The HUD's notice line while stopped ("Medical stop: 42 s").
    pub fn notice(&self, own: Option<RiderId>) -> Option<String> {
        if !self.on {
            return None;
        }
        let d = self.riders.get(&own?)?;
        if d.abandoned && d.stop.is_none() {
            return Some("Out of the event (DNF)".into());
        }
        if let Some(line) = d.stop_line() {
            return Some(line);
        }
        if d.flat.iter().any(|f| *f) {
            return Some("Puncture: stop (down) to mend it, or ride on slowly".into());
        }
        None
    }

    /// The text of `ride.damage` (console): the meters and the labels.
    pub fn summary(&self, own: Option<RiderId>) -> String {
        if !self.on {
            return "damage: off".into();
        }
        let Some(d) = own.and_then(|id| self.riders.get(&id)) else {
            return "damage: on".into();
        };
        let mut s = format!(
            "damage: on\nrider {:.0} % ({}), bike {:.0} % ({}), {} crash{}",
            d.rider * 100.0,
            d.injury().label(),
            d.bike() * 100.0,
            d.bike_level().label(),
            d.crashes,
            if d.crashes == 1 { "" } else { "es" }
        );
        for p in Part::ALL {
            if d.part(p) < 1.0 {
                s.push_str(&format!("\n  {} {:.0} %", p.label(), d.part(p) * 100.0));
            }
        }
        for l in d.labels() {
            s.push_str(&format!("\n  {l}"));
        }
        s
    }
}

/// The damage dot of a rider (12F).
pub fn dot(d: &Damage) -> Option<Status> {
    let worst = d.injury().status().max(d.bike_level().status());
    match worst {
        Status::Good => None,
        Status::Warning | Status::Serious => Some(Status::Warning),
        Status::Critical => Some(Status::Critical),
    }
}

/// "−12 % bike" / "−8 % rider, −12 % bike".
pub fn loss_text(rider: f64, bike: f64) -> Option<String> {
    let pct = |v: f64| (v * 100.0).round() as i64;
    match (pct(rider), pct(bike)) {
        (0, 0) => None,
        (0, b) => Some(format!("−{b} % bike")),
        (r, 0) => Some(format!("−{r} % rider")),
        (r, b) => Some(format!("−{r} % rider, −{b} % bike")),
    }
}

fn ease_out(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t) * (1.0 - t)
}

/// The part groups of the HUD's status line (spec 12F, 2026-12-21): the
/// frame, the wheels, the tyres, the chain (the drivetrain) and the bars
/// (handlebar, stem and brakes).
pub const GROUPS: [(&str, &[Part]); 5] = [
    ("Frame", &[Part::Frame]),
    ("Wheels", &[Part::FrontWheel, Part::RearWheel]),
    ("Tyres", &[Part::FrontTyre, Part::RearTyre]),
    ("Chain", &[Part::Drivetrain]),
    ("Bars", &[Part::Cockpit]),
];

/// A part group's state: its word and status – "flat" (a puncture) and
/// "broken" (a broken chain, a broken bike, a wheel beyond repair) are
/// critical; "damaged" where a part's damage has an effect or a label
/// (12E: a buckled wheel, a damaged drivetrain, a bent bar, a frame below
/// 80 %), in the part's status colour; "worn" for a scratch without an
/// effect; else "ok".
pub fn group_state(d: &Damage, parts: &[Part]) -> (&'static str, Status) {
    let affected = d.affected();
    let worst = parts.iter().map(|p| d.part(*p)).fold(1.0, f64::min);
    let flat = parts.iter().any(|p| match p {
        Part::FrontTyre => d.flat[0],
        Part::RearTyre => d.flat[1],
        _ => false,
    });
    let broken = parts.iter().any(|p| match p {
        Part::Drivetrain => d.chain_broken,
        Part::Frame => d.broken(),
        Part::FrontWheel | Part::RearWheel => d.part(*p) < BEYOND_REPAIR,
        _ => false,
    });
    if flat {
        ("flat", Status::Critical)
    } else if broken {
        ("broken", Status::Critical)
    } else if parts.iter().any(|p| affected & p.bit() != 0) {
        ("damaged", part_status(worst).max(Status::Warning))
    } else if worst < 0.995 {
        ("worn", Status::Good)
    } else {
        ("ok", Status::Good)
    }
}

/// The rider's effect on the ride (12E): "−6 % power" when hurt or
/// injured, "at most 50 % power" after a medical stop; `None` when the
/// injury has no effect.
pub fn rider_effect(d: &Damage) -> Option<String> {
    if d.limited {
        return Some(format!("at most {:.0} % power", LIMITED_POWER * 100.0));
    }
    let loss = (damage::injury_power_loss(d.rider) * 100.0).round();
    (loss >= 1.0).then(|| format!("−{loss:.0} % power"))
}

/// The damaged parts with their effects on the ride (12E, the HUD's lines,
/// 2026-12-21): "rear wheel buckled: +25 % rolling resistance", "front
/// puncture: max 15 km/h, stop to repair", "drivetrain damaged: −4 %
/// power", "handlebar bent: steering −20 %"; a part without an effect is
/// named alone ("frame damaged").
pub fn effect_labels(d: &Damage, units: ocw_render::hud::Units) -> Vec<String> {
    let mut out = Vec::new();
    let pct = |v: f64| (v * 100.0).round();
    let mending = matches!(d.stop, Some(s) if s.kind == StopKind::Puncture);
    for (i, wheel) in [Part::FrontWheel, Part::RearWheel].into_iter().enumerate() {
        let side = if i == 0 { "front" } else { "rear" };
        if d.flat[i] {
            let (top, unit) = units.speed(damage::FLAT_MAX_MPS * 3.6);
            out.push(if mending {
                format!("{side} puncture: mending")
            } else {
                format!("{side} puncture: max {top:.0} {unit}, stop to repair")
            });
        }
        let c = d.part(wheel);
        if c < BUCKLED_BELOW {
            out.push(format!(
                "{} buckled: +{:.0} % rolling resistance",
                wheel.label(),
                pct(damage::buckle_crr(c))
            ));
        }
    }
    if d.chain_broken {
        out.push("chain broken: no drive until fixed".into());
    } else if d.part(Part::Drivetrain) < 0.95 {
        out.push(format!(
            "drivetrain damaged: −{:.0} % power",
            pct(damage::drivetrain_loss(d.part(Part::Drivetrain)))
        ));
    }
    if d.part(Part::Cockpit) < BENT_BAR_BELOW {
        out.push("handlebar bent: steering −20 %".into());
    }
    if d.broken() {
        out.push("bike broken: waiting for a spare".into());
    } else if d.part(Part::Frame) < BUCKLED_BELOW {
        out.push("frame damaged".into());
    }
    out
}

/// The widget of damage `d`; `hit`: the last hit, how long ago it was seen
/// and what it took off.
pub fn widget(
    d: &Damage,
    hit: Option<RecentHit>,
    units: ocw_render::hud::Units,
) -> DamageWidgetView {
    let recent = hit.filter(|h| (0.0..LOSS_S).contains(&h.age_s));
    let flash_at = |age: f64| {
        if age < FLASH_S {
            // Two flashes.
            (1.0 - age / FLASH_S) * (0.5 + 0.5 * (age * 14.0).cos())
        } else {
            0.0
        }
    };
    let meter = |value: f64, word: &str, status: Status, lost: f64| {
        let (shown, flash) = match recent {
            Some(h) if lost > 0.0 => (
                value + lost * (1.0 - ease_out(h.age_s / DROP_S)),
                flash_at(h.age_s),
            ),
            _ => (value, 0.0),
        };
        MeterView {
            shown: shown.clamp(0.0, 1.0) as f32,
            pct: (value * 100.0).round() as u32,
            word: word.into(),
            status,
            flash: flash.clamp(0.0, 1.0) as f32,
        }
    };
    let (rider_lost, bike_lost) = recent.map_or((0.0, 0.0), |h| (h.rider, h.bike));
    let injury: Injury = d.injury();
    let level: BikeLevel = d.bike_level();
    let mut parts = [None; PARTS];
    let affected = d.affected();
    for p in Part::ALL {
        if affected & p.bit() != 0 {
            let mut s = part_status(d.part(p)).max(Status::Warning);
            let flat = match p {
                Part::FrontTyre => d.flat[0],
                Part::RearTyre => d.flat[1],
                _ => false,
            };
            if flat || (p == Part::Drivetrain && d.chain_broken) || (p == Part::Frame && d.broken())
            {
                s = Status::Critical;
            }
            parts[p.index()] = Some(s);
        }
    }
    let groups = GROUPS
        .iter()
        .map(|(name, members)| {
            let (word, status) = group_state(d, members);
            let hit = recent.filter(|h| members.iter().any(|p| h.parts & p.bit() != 0));
            PartGroupView {
                name,
                word,
                status,
                flash: hit.map_or(0.0, |h| flash_at(h.age_s).clamp(0.0, 1.0) as f32),
            }
        })
        .collect();
    DamageWidgetView {
        rider: meter(d.rider, injury.label(), injury.status(), rider_lost),
        bike: meter(d.bike(), level.label(), level.status(), bike_lost),
        rider_effect: rider_effect(d),
        parts,
        groups,
        labels: effect_labels(d, units),
        loss: recent.and_then(|h| loss_text(h.rider, h.bike)),
        stop: d.stop_line(),
    }
}

/// The condition carried over between rides (spec §14 Phase 12 Q6): the
/// rider's injury and the bike's parts, with the real time it was saved
/// at (the injury heals over real time). The desktop keeps it in the
/// local wallet; anonymous browser riders never keep it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Carried {
    pub rider: f64,
    pub parts: [f64; PARTS],
    /// UTC unix seconds when the rider's condition was saved.
    pub at_unix: i64,
}

impl Carried {
    /// What the next ride starts with at `now_unix`: the injury healed by
    /// the real time since it was saved; the bike as it is (repairs are
    /// paid in the workshop).
    pub fn at(&self, now_unix: i64) -> (f64, [f64; PARTS]) {
        let hours = (now_unix - self.at_unix) as f64 / 3600.0;
        (damage::heal(self.rider, hours), self.parts)
    }

    /// The hello's damage at `now_unix` (`None`: fresh, nothing to say),
    /// and never for an anonymous rider.
    pub fn hello(
        carried: Option<&Carried>,
        anonymous: bool,
        now_unix: i64,
    ) -> Option<v1::DamageState> {
        if anonymous {
            return None;
        }
        let (rider, parts) = carried?.at(now_unix);
        (rider < 1.0 || parts.iter().any(|c| *c < 1.0))
            .then(|| ocw_protocol::carried_damage(rider, &parts))
    }

    /// What to keep of the server's damage `d` at the end of (or during)
    /// a ride at `now_unix`; `None` for anonymous riders. A spare bike's
    /// damage is not the own bike's: the bike keeps `before`'s parts.
    pub fn keep(
        d: &Damage,
        before: Option<&Carried>,
        anonymous: bool,
        now_unix: i64,
    ) -> Option<Carried> {
        if anonymous {
            return None;
        }
        let parts = match (d.spare, before) {
            (true, Some(b)) => b.parts,
            (true, None) => [1.0; PARTS],
            (false, _) => d.parts,
        };
        Some(Carried {
            rider: d.rider,
            parts,
            at_unix: now_unix,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_sim::damage::Loss;

    fn snapshot(tick: u64, damage: bool, riders: Vec<(u32, Option<&Damage>)>) -> v1::Snapshot {
        v1::Snapshot {
            server_tick: tick,
            damage,
            riders: riders
                .into_iter()
                .map(|(id, d)| v1::RiderUpdate {
                    rider_id: id,
                    damage: d.map(ocw_protocol::damage_to_wire),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }

    fn hurt() -> Damage {
        let mut d = Damage::fresh();
        d.rider = 0.62;
        d.parts[Part::RearWheel.index()] = 0.3;
        d.last_hit = Some(Loss {
            tick: 1000,
            rider: 0.08,
            bike: 0.12,
            parts: Part::RearWheel.bit(),
            crash: true,
        });
        d
    }

    #[test]
    fn hud_widget_states() {
        let me = RiderId(1);
        let mut c = DamageClient::default();
        c.on_snapshot(
            &snapshot(990, true, vec![(1, Some(&Damage::fresh()))]),
            10.0,
            Some(me),
        );
        let w = c.widget(Some(me), 10.0).unwrap();
        assert_eq!((w.rider.pct, w.rider.word.as_str()), (100, "fine"));
        assert_eq!(w.rider.status, Status::Good);
        assert!(w.labels.is_empty() && w.loss.is_none());
        assert!(w.parts.iter().all(|p| p.is_none()));
        // A crash: the loss shows for 2 s, the bar drops, the icon flashes.
        c.on_snapshot(
            &snapshot(1005, true, vec![(1, Some(&hurt()))]),
            11.0,
            Some(me),
        );
        let w = c.widget(Some(me), 11.05).unwrap();
        assert_eq!(w.loss.as_deref(), Some("−8 % rider, −12 % bike"));
        assert_eq!(w.rider.word, "hurt");
        assert_eq!(w.rider.status, Status::Warning);
        assert!(
            w.rider.shown > 0.66,
            "the bar starts where it was: {}",
            w.rider.shown
        );
        assert!(w.bike.flash > 0.5);
        assert_eq!(w.parts[Part::RearWheel.index()], Some(Status::Serious));
        assert_eq!(
            w.labels,
            ["rear wheel buckled: +29 % rolling resistance"],
            "the part with its effect"
        );
        assert_eq!(w.rider_effect.as_deref(), Some("−4 % power"));
        // The parts line: the wheels damaged and flashing, the rest ok.
        let g: Vec<_> = w.groups.iter().map(|g| (g.name, g.word)).collect();
        assert_eq!(
            g,
            [
                ("Frame", "ok"),
                ("Wheels", "damaged"),
                ("Tyres", "ok"),
                ("Chain", "ok"),
                ("Bars", "ok")
            ]
        );
        assert_eq!(w.groups[1].status, Status::Serious);
        assert!(w.groups[1].flash > 0.5, "the hit group flashes");
        assert!(
            w.groups
                .iter()
                .filter(|g| g.name != "Wheels")
                .all(|g| g.flash == 0.0)
        );
        let later = c.widget(Some(me), 11.0 + DROP_S + 0.1).unwrap();
        assert!((later.rider.shown - 0.62).abs() < 1e-6, "dropped");
        let calm = c.widget(Some(me), 11.0 + FLASH_S + 0.05).unwrap();
        assert_eq!(calm.rider.flash, 0.0);
        assert!(calm.loss.is_some(), "the loss stays 2 s");
        let gone = c.widget(Some(me), 11.0 + LOSS_S + 0.1).unwrap();
        assert!(gone.loss.is_none());
        // The same hit again (2 Hz) does not restart the animation.
        c.on_snapshot(
            &snapshot(1030, true, vec![(1, Some(&hurt()))]),
            14.0,
            Some(me),
        );
        assert!(c.widget(Some(me), 14.0).unwrap().loss.is_none());
        // A snapshot without damage keeps the last.
        c.on_snapshot(&snapshot(1035, true, vec![(1, None)]), 14.1, Some(me));
        assert_eq!(c.widget(Some(me), 14.1).unwrap().rider.pct, 62);
        // Damage off: hidden, no effects.
        c.on_snapshot(&snapshot(1040, false, vec![(1, None)]), 14.2, Some(me));
        assert!(c.widget(Some(me), 14.2).is_none());
        assert!(c.effects(Some(me)).is_none());
        assert_eq!(c.dot(me), None);
    }

    /// The user (2026-11-19): with damage on the widget is always shown,
    /// at 100 % before any hit – also before the server's first damage of
    /// the rider (it comes at 2 Hz); never with damage off or without an
    /// own rider.
    #[test]
    fn the_widget_shows_at_100_percent_before_any_hit() {
        let me = RiderId(1);
        let mut c = DamageClient::default();
        assert!(c.widget(Some(me), 0.0).is_none(), "damage off");
        c.on_snapshot(&snapshot(3, true, vec![(1, None)]), 0.1, Some(me));
        let w = c.widget(Some(me), 0.1).expect("shown at once");
        assert_eq!((w.rider.pct, w.bike.pct), (100, 100));
        assert_eq!(
            (w.rider.word.as_str(), w.bike.word.as_str()),
            ("fine", "fine")
        );
        assert_eq!(
            (w.rider.status, w.bike.status),
            (Status::Good, Status::Good)
        );
        assert!(w.parts.iter().all(|p| p.is_none()) && w.labels.is_empty());
        assert!(w.loss.is_none() && w.stop.is_none());
        assert!(w.rider_effect.is_none());
        assert!(
            w.groups
                .iter()
                .all(|g| g.word == "ok" && g.status == Status::Good)
        );
        assert_eq!(w.groups.len(), 5);
        assert!(c.widget(None, 0.1).is_none(), "no own rider");
        c.on_snapshot(
            &snapshot(25, true, vec![(1, Some(&Damage::fresh()))]),
            0.5,
            Some(me),
        );
        assert_eq!(c.widget(Some(me), 0.5).unwrap().bike.pct, 100);
        c.on_snapshot(&snapshot(30, false, vec![(1, None)]), 0.6, Some(me));
        assert!(c.widget(Some(me), 0.6).is_none(), "damage off again");
    }

    #[test]
    fn a_hit_from_an_earlier_ride_does_not_animate() {
        let me = RiderId(1);
        let mut c = DamageClient::default();
        let mut d = hurt();
        d.last_hit.as_mut().unwrap().tick = 10;
        c.on_snapshot(&snapshot(5000, true, vec![(1, Some(&d))]), 3.0, Some(me));
        assert!(c.widget(Some(me), 3.0).unwrap().loss.is_none());
    }

    #[test]
    fn dots_effects_and_notices() {
        let mut c = DamageClient::default();
        let mut bad = Damage::fresh();
        bad.rider = 0.1;
        let mut flat = Damage::fresh();
        flat.flat[1] = true;
        c.on_snapshot(
            &snapshot(
                50,
                true,
                vec![
                    (1, Some(&Damage::fresh())),
                    (2, Some(&hurt())),
                    (3, Some(&bad)),
                    (4, Some(&flat)),
                ],
            ),
            1.0,
            Some(RiderId(4)),
        );
        assert_eq!(c.dot(RiderId(1)), None);
        assert_eq!(c.dot(RiderId(2)), Some(Status::Warning));
        assert_eq!(c.dot(RiderId(3)), Some(Status::Critical));
        assert!(c.effects(Some(RiderId(4))).speed_cap.is_some());
        assert!(c.notice(Some(RiderId(4))).unwrap().starts_with("Puncture"));
        assert!(c.visible(RiderId(2)).unwrap().bent[1] > 0.0);
        assert_eq!(c.visible(RiderId(1)), None);
        // Riders who left are forgotten.
        c.on_snapshot(&snapshot(55, true, vec![(1, None)]), 1.1, None);
        assert!(c.damage(RiderId(2)).is_none());
    }

    #[test]
    fn carried_condition_heals_over_real_time_and_anonymous_riders_keep_nothing() {
        let mut parts = [1.0; PARTS];
        parts[Part::Frame.index()] = 0.6;
        let c = Carried {
            rider: 0.4,
            parts,
            at_unix: 1_000_000,
        };
        let (r, p) = c.at(1_000_000 + 3 * 3600);
        assert!((r - 0.7).abs() < 1e-9, "{r}");
        assert_eq!(
            p, parts,
            "the bike is repaired in the workshop, not by time"
        );
        assert!(Carried::hello(Some(&c), false, 1_000_000).is_some());
        assert!(
            Carried::hello(Some(&c), true, 1_000_000).is_none(),
            "anonymous"
        );
        assert!(Carried::hello(None, false, 1_000_000).is_none());
        let fresh = Carried {
            rider: 0.9,
            parts: [1.0; PARTS],
            at_unix: 0,
        };
        assert!(
            Carried::hello(Some(&fresh), false, 7200).is_none(),
            "healed: nothing to say"
        );
        // Keeping the server's damage; a spare bike keeps the own one's.
        let mut d = hurt();
        let kept = Carried::keep(&d, Some(&c), false, 5).unwrap();
        assert_eq!(kept.parts, d.parts);
        assert_eq!(kept.at_unix, 5);
        d.spare = true;
        assert_eq!(Carried::keep(&d, Some(&c), false, 5).unwrap().parts, parts);
        assert!(Carried::keep(&d, Some(&c), true, 5).is_none());
    }

    /// Every part group's word and status (2026-12-21: ok / worn /
    /// damaged / flat / broken) and the effects on the ride.
    #[test]
    fn part_groups_and_effects() {
        let state = |d: &Damage, name: &str| {
            let (_, parts) = GROUPS.iter().find(|(n, _)| *n == name).unwrap();
            group_state(d, parts)
        };
        let mut d = Damage::fresh();
        assert_eq!(state(&d, "Frame"), ("ok", Status::Good));
        d.parts[Part::Frame.index()] = 0.9;
        assert_eq!(state(&d, "Frame"), ("worn", Status::Good), "no effect yet");
        d.parts[Part::Frame.index()] = 0.6;
        assert_eq!(state(&d, "Frame"), ("damaged", Status::Warning));
        d.parts[Part::FrontWheel.index()] = 0.2;
        assert_eq!(state(&d, "Wheels"), ("damaged", Status::Serious));
        d.parts[Part::RearWheel.index()] = 0.05;
        assert_eq!(state(&d, "Wheels"), ("broken", Status::Critical));
        d.flat[1] = true;
        assert_eq!(state(&d, "Tyres"), ("flat", Status::Critical));
        d.parts[Part::Drivetrain.index()] = 0.9;
        assert_eq!(state(&d, "Chain"), ("damaged", Status::Warning));
        d.chain_broken = true;
        assert_eq!(state(&d, "Chain"), ("broken", Status::Critical));
        d.parts[Part::Cockpit.index()] = 0.7;
        assert_eq!(state(&d, "Bars"), ("damaged", Status::Warning));
        let l = effect_labels(&d, ocw_render::hud::Units::Metric);
        assert!(
            l.contains(&"rear puncture: max 15 km/h, stop to repair".into()),
            "{l:?}"
        );
        assert!(
            l.iter()
                .any(|x| x.starts_with("front wheel buckled: +")
                    && x.ends_with(" % rolling resistance")),
            "{l:?}"
        );
        assert!(
            l.contains(&"chain broken: no drive until fixed".into()),
            "{l:?}"
        );
        assert!(
            l.contains(&"handlebar bent: steering −20 %".into()),
            "{l:?}"
        );
        assert!(l.contains(&"frame damaged".into()), "{l:?}");
        let mut dt = Damage::fresh();
        dt.parts[Part::Drivetrain.index()] = 0.5;
        assert_eq!(
            effect_labels(&dt, ocw_render::hud::Units::Metric),
            ["drivetrain damaged: −6 % power"]
        );
        // The rider: no effect when bruised, the power loss when hurt or
        // injured, the limit after a medical stop.
        let mut r = Damage::fresh();
        r.rider = 0.8;
        assert_eq!(rider_effect(&r), None);
        r.rider = 0.3;
        assert_eq!(rider_effect(&r).as_deref(), Some("−14 % power"));
        r.limited = true;
        assert_eq!(rider_effect(&r).as_deref(), Some("at most 50 % power"));
    }

    #[test]
    fn loss_texts() {
        assert_eq!(loss_text(0.0, 0.12), Some("−12 % bike".into()));
        assert_eq!(loss_text(0.081, 0.0), Some("−8 % rider".into()));
        assert_eq!(loss_text(0.001, 0.002), None);
    }
}
