//! A room's scheduled event (spec 6.2 *Rooms*): an organiser's group ride,
//! race or time trial that the server starts by itself at its time, with
//! the organiser's rules, locked like any organiser's event – riders can
//! neither start nor change it; only the room's organiser (the account
//! named by the room) may cancel it or start another. When it is over its
//! results stay, for the hosting service that closes the room.
//!
//! The event itself is the session's usual event ([`ocw_sim::Event`],
//! started through the same code as an event request); this only times
//! its start and keeps what became of it. The embedding gives the wall
//! clock ([`GameServer::poll_scheduled_event`]), so tests use their own.

use std::collections::{BTreeMap, BTreeSet};

use ocw_core::RiderId;
use ocw_protocol::v1;
use ocw_sim::EventPhase;
use serde::{Deserialize, Serialize};

use crate::GameServer;

/// A room's event as the server is to start it.
#[derive(Debug, Clone, PartialEq)]
pub struct ScheduledEvent {
    /// GO (Unix s): the start pen opens `pen_s` before it (at least
    /// [`ocw_sim::event::COUNTDOWN_S`]).
    pub start_unix_s: i64,
    /// The event and its organiser's rules, as an event request takes them.
    pub start: v1::EventStart,
    /// The start pen (s; spec 6.2 *Start pen*): from then the riders there
    /// stand in the start formation in the order they came, held until GO;
    /// 0: only the 5 s countdown.
    pub pen_s: u32,
    /// Draws the start's announcer ([`ocw_sim::event::Announcer::for_seed`]):
    /// the room and the start, so the same event always gets the same
    /// voice and every rider in it hears it.
    pub announcer_seed: u64,
}

impl ScheduledEvent {
    /// When the start pen opens (Unix ms).
    pub fn pen_opens_ms(&self) -> i64 {
        let countdown_ms = (ocw_sim::event::COUNTDOWN_S * 1000.0) as i64;
        self.start_unix_s * 1000 - (i64::from(self.pen_s) * 1000).max(countdown_ms)
    }
}

/// Where a room's event is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoomEventState {
    /// Announced: before its countdown.
    Scheduled,
    /// The field is held at the start line until GO.
    Countdown,
    Running,
    /// Every entrant finished or is DNF (races and time trials; a group
    /// ride runs until the room closes).
    Finished,
    /// The organiser cancelled it (or replaced it with another event).
    Cancelled,
}

impl RoomEventState {
    /// The word in logs and files.
    pub fn word(self) -> &'static str {
        match self {
            Self::Scheduled => "scheduled",
            Self::Countdown => "countdown",
            Self::Running => "running",
            Self::Finished => "finished",
            Self::Cancelled => "cancelled",
        }
    }
}

/// One rider's result of a finished event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoomResult {
    /// 1-based: finishers by time, then DNFs.
    pub place: u32,
    /// The account (the access token's `sub`) of a signed-in rider.
    pub sub: Option<String>,
    /// The name the rider rode under.
    pub name: String,
    /// Seconds from GO to the finish line (`None`: did not finish, or a
    /// group ride).
    pub time_s: Option<f64>,
    /// A group ride's result (spec 6.2 Q2): the distance ridden in it (m).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distance_m: Option<f64>,
    pub dnf: bool,
    /// Why not finished: "left", "over the time limit", "badly injured",
    /// "bike broken".
    pub dnf_reason: Option<String>,
    /// A server-side bot.
    pub bot: bool,
}

/// A room's event now (spec 6.2 *Rooms*: in its `RoomStatus`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoomEventStatus {
    pub state: RoomEventState,
    /// GO as scheduled (Unix s).
    pub start_unix_s: i64,
    /// When it finished or was cancelled (Unix s).
    pub finished_at_unix_s: Option<i64>,
    /// The results, once finished.
    pub results: Vec<RoomResult>,
    /// Why it has not started at its time (e.g. "no riders"; it starts as
    /// soon as it can).
    pub error: Option<String>,
}

impl RoomEventStatus {
    /// An event not started yet (a room whose world still loads).
    pub fn scheduled(start_unix_s: i64) -> Self {
        Self {
            state: RoomEventState::Scheduled,
            start_unix_s,
            finished_at_unix_s: None,
            results: Vec::new(),
            error: None,
        }
    }
}

/// The scheduled event in a [`GameServer`].
#[derive(Debug, Clone)]
pub(crate) struct Scheduled {
    event: ScheduledEvent,
    /// The session's event id once started.
    id: Option<u32>,
    status: RoomEventStatus,
    /// The entrants' accounts and the bots among them, at the start (a
    /// rider who left is still in the results).
    accounts: BTreeMap<RiderId, String>,
    bots: BTreeSet<RiderId>,
    /// After a start that failed: the next try (Unix ms; once a second).
    retry_at_ms: i64,
    /// GO as wall time once started (Unix ms; the start time, or later if
    /// it could only start late).
    go_ms: Option<i64>,
}

impl GameServer {
    /// A room's scheduled event (spec 6.2 *Rooms*); `None` removes it.
    pub fn set_scheduled_event(&mut self, event: Option<ScheduledEvent>) {
        self.scheduled = event.map(|event| Scheduled {
            status: RoomEventStatus::scheduled(event.start_unix_s),
            event,
            id: None,
            accounts: BTreeMap::new(),
            bots: BTreeSet::new(),
            retry_at_ms: i64::MIN,
            go_ms: None,
        });
    }

    /// A scheduled event's wire extras for its event state: GO as wall
    /// time and the announcer (spec 6.2 *Start pen*); `None` for any other
    /// event.
    pub(crate) fn scheduled_extras(
        &self,
        event_id: u32,
    ) -> Option<(i64, ocw_sim::event::Announcer)> {
        let s = self.scheduled.as_ref().filter(|s| s.id == Some(event_id))?;
        Some((
            s.go_ms?,
            ocw_sim::event::Announcer::for_seed(s.event.announcer_seed),
        ))
    }

    /// A room's time of day (spec 6.2 *Rooms*): the world clock shows local
    /// `hours` (0 – 24) at the course's place on today's date and runs on
    /// from there at real speed (the time machine's offset).
    pub fn set_time_of_day(&mut self, hours: f32) -> Result<(), String> {
        if !hours.is_finite() || !(0.0..24.0).contains(&hours) {
            return Err(format!("time of day {hours}: 0 to 24 hours"));
        }
        let (lat, lon) = self.geo_origin.unwrap_or(ocw_sky::zone::DEFAULT_PLACE);
        let zone = ocw_sky::zone::Zone::get(&ocw_sky::zone::zone_for(lat, lon))?;
        let t = self.session_time_s();
        let s = (f64::from(hours) * 3600.0).round() as u32;
        let at = zone.at_time_of_day(self.clock.real(t), (s / 3600, s / 60 % 60, s % 60))?;
        self.clock.set_offset(t, at - self.clock.real(t))
    }

    /// A room's organiser: the account (`sub`) whose rider is the session's
    /// host and may start and cancel events (spec 6.2 *Rooms*); `None`:
    /// the usual host rule.
    pub fn set_organiser(&mut self, sub: Option<String>) {
        self.organiser = sub.filter(|s| !s.trim().is_empty());
    }

    /// The organiser's account, if the room names one.
    pub fn organiser(&self) -> Option<&str> {
        self.organiser.as_deref()
    }

    /// The organiser's rider while signed in and connected.
    pub fn organiser_rider(&self) -> Option<RiderId> {
        let sub = self.organiser.as_deref()?;
        self.accounts
            .iter()
            .find(|(_, a)| a.account_id == sub)
            .and_then(|(c, _)| self.riders.get(c).copied())
    }

    /// Whether `rider` rides under the room's organiser account.
    pub fn is_organiser(&self, rider: RiderId) -> bool {
        self.organiser.is_some() && self.organiser_rider() == Some(rider)
    }

    /// The scheduled event now (`None`: the room has none).
    pub fn scheduled_event_status(&self) -> Option<RoomEventStatus> {
        self.scheduled.as_ref().map(|s| s.status.clone())
    }

    /// Times the scheduled event by the wall clock `now_unix_ms` (the game
    /// loop's, before each tick; tests give their own): its start pen
    /// opens `pen_s` before GO (spec 6.2 *Start pen*: the riders there in
    /// the start formation in the order they came, held, later ones
    /// behind them), its countdown ends exactly at the start time, so
    /// nobody rides off before it; then what became of it is kept –
    /// finished with its results, or cancelled by the organiser.
    pub fn poll_scheduled_event(&mut self, now_unix_ms: i64) {
        let Some(mut s) = self.scheduled.take() else {
            return;
        };
        let now_s = now_unix_ms.div_euclid(1000);
        match s.status.state {
            RoomEventState::Scheduled => {
                if now_unix_ms >= s.event.pen_opens_ms() && now_unix_ms >= s.retry_at_ms {
                    s.retry_at_ms = now_unix_ms + 1000;
                    // GO at the start time; one that could only start
                    // later still gets the 5 s countdown.
                    let tick_ms = ocw_core::SIM_DT * 1000.0;
                    let left = (s.event.start_unix_s * 1000 - now_unix_ms) as f64 / tick_ms;
                    let ticks = (left.round().max(0.0) as u64).max(ocw_sim::event::COUNTDOWN_TICKS);
                    let (ok, message) = self.begin_event_with(&s.event.start, ticks);
                    match self.session.event().filter(|_| ok) {
                        Some(ev) => {
                            s.go_ms = Some(now_unix_ms + (ticks as f64 * tick_ms).round() as i64);
                            tracing::info!(event = ev.id, %message, "scheduled event started");
                            s.id = Some(ev.id);
                            s.status.state = RoomEventState::Countdown;
                            s.status.error = None;
                            s.bots = self.session.bots().into_iter().collect();
                            s.accounts = ev
                                .entrants
                                .iter()
                                .filter_map(|e| {
                                    let conn = self.conn_of(e.id)?;
                                    Some((e.id, self.accounts.get(&conn)?.account_id.clone()))
                                })
                                .collect();
                        }
                        None => {
                            if s.status.error.as_deref() != Some(message.as_str()) {
                                tracing::warn!(%message, "scheduled event not started yet");
                            }
                            s.status.error = Some(message);
                        }
                    }
                }
            }
            RoomEventState::Countdown | RoomEventState::Running => {
                match self.session.event().filter(|e| Some(e.id) == s.id) {
                    Some(ev) => match ev.phase {
                        EventPhase::Scheduled | EventPhase::Countdown => {
                            // Riders who came into the pen later: their
                            // accounts too (spec 6.2 *Start pen*).
                            for e in &ev.entrants {
                                if !s.accounts.contains_key(&e.id)
                                    && let Some(a) =
                                        self.conn_of(e.id).and_then(|c| self.accounts.get(&c))
                                {
                                    s.accounts.insert(e.id, a.account_id.clone());
                                }
                            }
                        }
                        EventPhase::Running => s.status.state = RoomEventState::Running,
                        EventPhase::Finished => {
                            s.status.state = RoomEventState::Finished;
                            s.status.finished_at_unix_s = Some(now_s);
                            s.status.results = self
                                .session
                                .event_standings()
                                .into_iter()
                                .map(|st| RoomResult {
                                    place: st.position,
                                    sub: s.accounts.get(&st.id).cloned(),
                                    name: st.name,
                                    time_s: st.finish_s,
                                    // A group ride: the distance ridden.
                                    distance_m: ev
                                        .kind
                                        .length_m()
                                        .is_none()
                                        .then_some((st.progress_m * 10.0).round() / 10.0),
                                    dnf: st.dnf,
                                    dnf_reason: st.dnf_reason.map(|r| r.label().to_owned()),
                                    bot: s.bots.contains(&st.id),
                                })
                                .collect();
                            tracing::info!(
                                riders = s.status.results.len(),
                                "scheduled event finished"
                            );
                        }
                    },
                    None => {
                        s.status.state = RoomEventState::Cancelled;
                        s.status.finished_at_unix_s = Some(now_s);
                        tracing::info!("scheduled event cancelled");
                    }
                }
            }
            RoomEventState::Finished | RoomEventState::Cancelled => {}
        }
        self.scheduled = Some(s);
    }
}

/// Signed-in test riders for the rooms' tests (made-up accounts).
#[cfg(test)]
pub(crate) mod test_riders {
    use crate::{ConnectionId, GameServer, RiderId};
    use ocw_auth::jwt::{AccessClaims, Jwk, Jwks, TYP_ACCESS, key_id, sign};
    use ocw_protocol::v1::{self, client_message::Msg as C, server_message::Msg as S};
    use ocw_protocol::{client_message, decode_server, encode};

    const ISS: &str = "https://accounts.example.org";

    fn key() -> ed25519_dalek::SigningKey {
        ed25519_dalek::SigningKey::from_bytes(&[7; 32])
    }

    /// The sign-in check of a test server.
    pub fn verifier() -> std::sync::Arc<ocw_auth::Verifier> {
        let k = key().verifying_key();
        std::sync::Arc::new(ocw_auth::Verifier::new(
            ISS,
            ocw_auth::DEFAULT_AUDIENCE,
            Jwks {
                keys: vec![Jwk::ed25519(&key_id(&k), &k)],
            },
        ))
    }

    /// An access token of account `sub` named `name`.
    pub fn token(sub: &str, name: &str) -> String {
        let now = crate::unix_now_ms() / 1000;
        let c = AccessClaims {
            iss: ISS.into(),
            sub: sub.into(),
            aud: ocw_auth::DEFAULT_AUDIENCE.into(),
            exp: now + 3600,
            iat: now - 1,
            jti: format!("j-{sub}"),
            client_id: ocw_auth::CLIENT_DESKTOP.into(),
            scope: "openid".into(),
            name: name.into(),
            auth_time: now,
            providers: Vec::new(),
        };
        let k = key();
        sign(&c, &k, &key_id(&k.verifying_key()), TYP_ACCESS)
    }

    /// A rider joins, signed in as `sub` (or anonymous under `name`).
    pub fn join(server: &mut GameServer, name: &str, sub: Option<&str>) -> (ConnectionId, RiderId) {
        let conn = server.connect();
        let reply = server.handle(
            conn,
            &encode(&client_message(C::Hello(v1::Hello {
                protocol_version: ocw_protocol::PROTOCOL_VERSION,
                display_name: name.into(),
                access_token: sub.map(|s| token(s, name)),
                ..Default::default()
            }))),
        );
        match decode_server(&reply[0]).unwrap() {
            S::Welcome(w) => (conn, RiderId(w.rider_id)),
            m => panic!("{m:?}"),
        }
    }

    /// A rider's event request and the server's answer.
    pub fn ask(
        server: &mut GameServer,
        conn: ConnectionId,
        req: v1::event_request::Req,
    ) -> (bool, String) {
        let reply = server.handle(
            conn,
            &encode(&client_message(C::Event(v1::EventRequest {
                req: Some(req),
            }))),
        );
        reply
            .iter()
            .find_map(|b| match decode_server(b) {
                Ok(S::DevResult(r)) => Some((r.ok, r.message)),
                _ => None,
            })
            .expect("an answer")
    }
}

#[cfg(test)]
mod tests {
    use super::test_riders::{ask, join, verifier};
    use super::*;
    use crate::ServerConfig;
    use ocw_protocol::v1::event_request::Req;

    const T0_MS: i64 = 1_800_000_000_000;

    fn server() -> GameServer {
        GameServer::new(
            ocw_world::Route::test_loop(),
            ServerConfig {
                auth: Some(verifier()),
                real_epoch_ms: Some(T0_MS),
                ..Default::default()
            },
        )
    }

    fn group_ride(start_unix_s: i64) -> ScheduledEvent {
        ScheduledEvent {
            start_unix_s,
            start: ocw_protocol::event_start(
                &ocw_sim::EventSpec::GroupRide {
                    target_w: Some(180.0),
                },
                Some(2),
            ),
            pen_s: 0,
            announcer_seed: 7,
        }
    }

    /// Spec 6.2 *Rooms*: the organiser's account is the host and may
    /// cancel the scheduled event; another signed-in rider (connected
    /// longer) and an anonymous one may neither start nor cancel it.
    #[test]
    fn only_the_organiser_may_cancel_the_scheduled_event() {
        let mut s = server();
        s.set_organiser(Some("acc-ada-rider".into()));
        s.set_scheduled_event(Some(group_ride(T0_MS / 1000 + 10)));
        let (bea, bea_id) = join(&mut s, "Bea Climber", Some("acc-bea-climber"));
        let (anon, _) = join(&mut s, "Cy Sprinter", None);
        assert_eq!(s.host(), None, "the organiser is not here yet");
        let (ada, ada_id) = join(&mut s, "Ada Rider", Some("acc-ada-rider"));
        assert_eq!(s.host(), Some(ada_id));
        assert!(s.is_organiser(ada_id) && !s.is_organiser(bea_id));
        let mut now = T0_MS;
        let mut countdown_at = None;
        while countdown_at.is_none() && now < T0_MS + 20_000 {
            s.poll_scheduled_event(now);
            s.tick();
            if s.scheduled_event_status().unwrap().state == RoomEventState::Countdown {
                countdown_at = Some(now);
            }
            now += 20;
        }
        assert_eq!(countdown_at, Some(T0_MS + 5_000), "5 s before GO");
        for c in [bea, anon] {
            let (ok, msg) = ask(&mut s, c, Req::Cancel(true));
            assert!(!ok && msg.contains("organizer"), "{msg}");
            let start = ocw_protocol::event_start(
                &ocw_sim::EventSpec::Race {
                    laps: None,
                    length_m: Some(200.0),
                },
                None,
            );
            let (ok, msg) = ask(&mut s, c, Req::Start(start));
            assert!(!ok && msg.contains("organizer"), "{msg}");
        }
        assert!(
            s.session
                .event()
                .is_some_and(|e| e.kind.length_m().is_none()),
            "still the group ride"
        );
        let (ok, msg) = ask(&mut s, ada, Req::Cancel(true));
        assert!(ok, "{msg}");
        s.poll_scheduled_event(now);
        let st = s.scheduled_event_status().unwrap();
        assert_eq!(st.state, RoomEventState::Cancelled);
        assert_eq!(st.finished_at_unix_s, Some(now / 1000));
        // Without an organiser: the usual host, and nobody starts events.
        let mut plain = server();
        let (c, first) = join(&mut plain, "Bea Climber", Some("acc-bea-climber"));
        assert_eq!(plain.host(), Some(first));
        assert!(!ask(&mut plain, c, Req::Cancel(true)).0);
    }

    /// A scheduled event that cannot start at its time (nobody there, no
    /// bots) waits and tries again once a second, saying why.
    #[test]
    fn a_scheduled_event_without_riders_waits() {
        let mut s = server();
        let mut ev = group_ride(T0_MS / 1000);
        ev.start.bots = None;
        s.set_scheduled_event(Some(ev));
        s.poll_scheduled_event(T0_MS);
        let st = s.scheduled_event_status().unwrap();
        assert_eq!(st.state, RoomEventState::Scheduled);
        assert!(
            st.error.as_deref().is_some_and(|e| e.contains("no riders")),
            "{st:?}"
        );
        join(&mut s, "Ada Rider", None);
        s.poll_scheduled_event(T0_MS + 500);
        assert_eq!(
            s.scheduled_event_status().unwrap().state,
            RoomEventState::Scheduled,
            "the next try a second later"
        );
        s.poll_scheduled_event(T0_MS + 1000);
        let st = s.scheduled_event_status().unwrap();
        assert_eq!(st.state, RoomEventState::Countdown);
        assert_eq!(st.error, None);
    }

    /// A rider's trainer sample (watts) as the client sends it.
    fn watts(server: &mut GameServer, conn: crate::ConnectionId, seq: u32, w: f32) {
        use ocw_protocol::v1::client_message::Msg as C;
        server.handle(
            conn,
            &ocw_protocol::encode(&ocw_protocol::client_message(C::Sample(v1::SensorSample {
                seq,
                power_w: Some(w),
                ..Default::default()
            }))),
        );
    }

    fn race(start_unix_s: i64, pen_s: u32) -> ScheduledEvent {
        ScheduledEvent {
            start_unix_s,
            start: ocw_protocol::event_start(
                &ocw_sim::EventSpec::Race {
                    laps: None,
                    length_m: Some(400.0),
                },
                Some(0),
            ),
            pen_s,
            announcer_seed: crate::rooms::RoomEvent::announcer_seed_for(
                "evening-race",
                start_unix_s,
            ),
        }
    }

    /// Spec 6.2 *Start pen*: the pen opens `pen_s` before GO, the riders
    /// there in the order they came, a later one behind them; 300 W from
    /// every trainer moves nobody until GO, exactly at the start time; the
    /// event state tells the start time and the announcer.
    #[test]
    fn the_start_pen_holds_the_field_until_go_at_the_start_time() {
        let mut s = server();
        let go_s = T0_MS / 1000 + 130;
        s.set_scheduled_event(Some(race(go_s, 120)));
        let (ada, ada_id) = join(&mut s, "Ada Rider", None);
        let (bea, bea_id) = join(&mut s, "Bea Climber", None);
        let mut now = T0_MS;
        let mut seq = 0;
        let step = |s: &mut GameServer, now: &mut i64| {
            s.poll_scheduled_event(*now);
            s.tick();
            *now += 20;
        };
        while now < T0_MS + 9_000 {
            step(&mut s, &mut now);
        }
        assert_eq!(
            s.scheduled_event_status().unwrap().state,
            RoomEventState::Scheduled,
            "the pen opens 120 s before GO"
        );
        while s.scheduled_event_status().unwrap().state == RoomEventState::Scheduled {
            step(&mut s, &mut now);
        }
        assert_eq!(now - 20, go_s * 1000 - 120_000, "pen open at GO - 120 s");
        let ev = s.session.event().unwrap().clone();
        assert_eq!(
            ev.entrants.iter().map(|e| e.id).collect::<Vec<_>>(),
            [ada_id, bea_id]
        );
        let info = ocw_protocol::event_info(&s.event_state()).unwrap();
        assert_eq!(info.go_unix_ms, Some(go_s * 1000));
        assert_eq!(
            info.announcer,
            ocw_sim::event::Announcer::for_seed(crate::rooms::RoomEvent::announcer_seed_for(
                "evening-race",
                go_s
            ))
        );
        // Cy comes 30 s later: the back of the field.
        while now < go_s * 1000 - 90_000 {
            step(&mut s, &mut now);
        }
        let (cy, cy_id) = join(&mut s, "Cy Sprinter", None);
        assert_eq!(
            s.session.event().unwrap().entrants.last().map(|e| e.id),
            Some(cy_id)
        );
        // 300 W from every trainer, every quarter second, until GO.
        let start: Vec<f64> = s
            .session
            .event_standings()
            .iter()
            .map(|r| r.progress_m)
            .collect();
        let mut go_at = None;
        while now < go_s * 1000 + 3_000 {
            if now % 250 == 0 {
                seq += 1;
                for c in [ada, bea, cy] {
                    watts(&mut s, c, seq, 300.0);
                }
            }
            step(&mut s, &mut now);
            let ev = s.session.event().unwrap();
            if ev.phase < EventPhase::Running {
                let progress: Vec<f64> = s
                    .session
                    .event_standings()
                    .iter()
                    .map(|r| r.progress_m)
                    .collect();
                assert_eq!(
                    progress,
                    start,
                    "held at {} ms before GO",
                    go_s * 1000 - now
                );
            } else if go_at.is_none() {
                go_at = Some(now - 20);
            }
        }
        let go_at = go_at.expect("GO");
        assert!(
            (go_at - go_s * 1000).abs() <= 20,
            "GO {} ms off",
            go_at - go_s * 1000
        );
        for id in [ada_id, bea_id, cy_id] {
            assert!(
                s.session.rider_state(id).unwrap().speed > 0.0,
                "{id} rides after GO"
            );
        }
    }

    /// A pen of 0 s: only the 5 s countdown; a pen that opens late (the
    /// first rider comes 30 s before GO) still ends at the start time.
    #[test]
    fn a_short_or_late_pen_still_goes_at_the_start_time() {
        for (pen, first_rider_ms) in [(0, 0), (120, 100_000)] {
            let mut s = server();
            let go_s = T0_MS / 1000 + 130;
            s.set_scheduled_event(Some(race(go_s, pen)));
            let mut now = T0_MS;
            let mut joined = false;
            let mut countdown_at = None;
            while countdown_at.is_none() {
                if !joined && now >= T0_MS + first_rider_ms {
                    join(&mut s, "Ada Rider", None);
                    joined = true;
                }
                s.poll_scheduled_event(now);
                if s.scheduled_event_status().unwrap().state == RoomEventState::Countdown {
                    countdown_at = Some(now);
                }
                s.tick();
                now += 20;
            }
            let at = countdown_at.unwrap();
            let want = if pen == 0 {
                go_s * 1000 - 5_000
            } else {
                T0_MS + 100_000
            };
            assert_eq!(at, want, "pen {pen}");
            let ev = s.session.event().unwrap();
            let go_ms = at + ((ev.go_tick - ev.countdown_tick) as f64 * 20.0) as i64;
            assert_eq!(go_ms, go_s * 1000, "pen {pen}: GO at the start time");
        }
    }

    /// Spec 6.2 Q2 (b): a scheduled group ride with `duration_s` is
    /// finished after it, and the results list every rider with the
    /// distance ridden instead of a time.
    #[test]
    fn a_scheduled_group_ride_finishes_at_its_duration_with_distances() {
        let mut s = server();
        let go_s = T0_MS / 1000 + 5;
        let mut ev = group_ride(go_s);
        ev.start.duration_s = Some(600);
        s.set_scheduled_event(Some(ev));
        let (ada, _) = join(&mut s, "Ada Rider", Some("acc-ada-rider"));
        let mut now = T0_MS;
        let mut seq = 0;
        while s.scheduled_event_status().unwrap().state != RoomEventState::Finished
            && now < T0_MS + 700_000
        {
            if now % 250 == 0 {
                seq += 1;
                watts(&mut s, ada, seq, 220.0);
            }
            s.poll_scheduled_event(now);
            s.tick();
            now += 20;
        }
        let st = s.scheduled_event_status().unwrap();
        assert_eq!(st.state, RoomEventState::Finished);
        let ended = st.finished_at_unix_s.unwrap();
        assert!(
            (ended - (go_s + 600)).abs() <= 1,
            "ended at GO + {} s",
            ended - go_s
        );
        assert_eq!(
            st.results.len(),
            3,
            "Ada and the two bots: {:?}",
            st.results
        );
        for r in &st.results {
            assert_eq!(r.time_s, None, "{r:?}");
            let d = r.distance_m.expect("a distance");
            assert!(d > 1000.0, "{r:?}");
        }
        let ada = st.results.iter().find(|r| r.name == "Ada Rider").unwrap();
        assert_eq!(ada.sub.as_deref(), Some("acc-ada-rider"));
        assert!(
            st.results
                .windows(2)
                .all(|w| w[0].distance_m >= w[1].distance_m)
        );
        assert!(
            st.results
                .iter()
                .enumerate()
                .all(|(i, r)| r.place == i as u32 + 1)
        );
        let json = serde_json::to_value(&st).unwrap();
        assert!(json["results"][0]["distance_m"].is_number(), "{json}");
    }

    /// The room's time of day: local hours at the course's place.
    #[test]
    fn a_rooms_time_of_day_sets_the_clock() {
        let mut s = server();
        s.set_time_of_day(6.5).unwrap();
        let (lat, lon) = s.geo_origin.unwrap_or(ocw_sky::zone::DEFAULT_PLACE);
        let zone = ocw_sky::zone::Zone::get(&ocw_sky::zone::zone_for(lat, lon)).unwrap();
        let local = zone.local(s.clock.now(s.session_time_s()));
        assert_eq!(local.seconds_of_day(), 6 * 3600 + 30 * 60);
        assert!(s.set_time_of_day(24.0).is_err());
        assert!(s.set_time_of_day(f32::NAN).is_err());
    }
}
