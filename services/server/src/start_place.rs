//! Where a rider starts in a free-ride room (spec 4.7.5 *A start picked in
//! a room*): a Hello – or a Restart – may name a place on the globe
//! (`start_at`, picked in World → Where to ride), and the rider starts on
//! the road nearest it instead of at the room's start.
//!
//! The server checks the place: a free ride on the globe, no event the
//! rider is in, inside the room's bound (W5 (c)) and with a road within
//! [`START_REACH_M`]; else the rider starts where the ride starts and is
//! told why. On a lean world the roads round the place may not be loaded
//! (nobody was near for a while): the rider waits at the room's start
//! while the reader thread fetches them ([`WAIT_S`] at most) and is moved
//! when they are there – the game loop never waits for a file.

use super::*;
use ocw_protocol::v1;

/// A road farther from the place than this (m) is not its road
/// (`ocw_worldstore::world_list::START_REACH_M`, which the browser's local
/// server does not have).
pub const START_REACH_M: f64 = 3000.0;
#[cfg(not(target_arch = "wasm32"))]
const _: () = assert!(START_REACH_M == ocw_worldstore::world_list::START_REACH_M);

/// How long a rider waits for the roads round the place they picked (s of
/// session time) before they start at the ride's start.
pub const WAIT_S: f64 = 20.0;

/// A rider waiting for the roads round their place.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct WaitingStart {
    rider: RiderId,
    /// The place (x, z, the session's metres).
    at: [f64; 2],
    until_s: f64,
    /// A Restart (the ride starts anew there), not a join.
    restart: bool,
}

/// What came of a place asked for.
enum Asked {
    /// The rider is there.
    There,
    /// Its roads are being loaded.
    Waiting,
}

impl GameServer {
    /// Whether riders of this session may start at a place of their own
    /// (`Welcome.starts_at_place`, the join info's `any_start`): a free
    /// ride on the globe.
    pub fn starts_at_place(&self) -> bool {
        self.session.is_free_ride()
            && self.session.plan().is_none()
            && self.geo_projection().is_some()
    }

    /// The place in the session's metres, if a rider may start there.
    fn place_of_start(&self, p: &v1::PlaceOnEarth) -> Result<[f64; 2], String> {
        if !self.starts_at_place() {
            return Err("everyone starts at this ride's start".into());
        }
        if !((-90.0..=90.0).contains(&p.lat_deg) && (-180.0..=180.0).contains(&p.lon_deg)) {
            return Err("not a place".into());
        }
        let geo = self.geo_projection().ok_or("not on the globe")?;
        let at = geo.project(p.lat_deg, p.lon_deg);
        let beyond = self
            .session
            .network()
            .and_then(|n| n.tile_feed().map(|f| f.beyond_bound_m(at)))
            .unwrap_or(0.0);
        if !(at[0].is_finite() && at[1].is_finite()) || beyond > 0.0 {
            return Err("that place is too far from this ride".into());
        }
        Ok(at)
    }

    fn ask_start(
        &mut self,
        conn: ConnectionId,
        rider: RiderId,
        at: [f64; 2],
        restart: bool,
    ) -> Result<Asked, String> {
        let here = self
            .session
            .network()
            .and_then(|n| n.tile_feed().map(|f| f.has_roads_at(at)))
            .unwrap_or(true);
        if !here {
            tracing::info!(%rider, x = at[0], z = at[1], "the roads round the rider's start are being loaded");
            self.waiting_starts.insert(
                conn,
                WaitingStart {
                    rider,
                    at,
                    until_s: self.session_time_s() + WAIT_S,
                    restart,
                },
            );
            return Ok(Asked::Waiting);
        }
        if restart {
            self.session.restart_rider(rider)?;
        }
        self.session.start_rider_at(rider, at, START_REACH_M)?;
        tracing::info!(%rider, x = at[0], z = at[1], restart, "the rider starts at the place they picked");
        Ok(Asked::There)
    }

    /// A joining rider's `start_at`: there, or at the ride's start with the
    /// reason said.
    pub(super) fn start_joined_at(
        &mut self,
        conn: ConnectionId,
        rider: RiderId,
        place: &v1::PlaceOnEarth,
    ) {
        let done = self
            .place_of_start(place)
            .and_then(|at| self.ask_start(conn, rider, at, false));
        if let Err(e) = done {
            self.not_there(conn, rider, &e, false);
        }
    }

    /// A Restart at a place (the rider picked another one for the room
    /// they ride in).
    pub(super) fn restart_at(
        &mut self,
        conn: ConnectionId,
        rider: RiderId,
        place: &v1::PlaceOnEarth,
    ) -> S {
        let done = self
            .place_of_start(place)
            .and_then(|at| self.ask_start(conn, rider, at, true));
        let (ok, message) = match done {
            Ok(Asked::There) => (true, "you ride on from the place you picked".to_owned()),
            Ok(Asked::Waiting) => (true, "loading the roads of the place you picked".to_owned()),
            Err(e) => {
                tracing::info!(%rider, %e, "start place refused");
                (false, format!("{}{e}", ocw_protocol::NOT_MOVED))
            }
        };
        S::DevResult(v1::DevCommandResult { ok, message })
    }

    fn not_there(&mut self, conn: ConnectionId, rider: RiderId, why: &str, restart: bool) {
        tracing::info!(%rider, %why, "start place refused");
        let message = if restart {
            format!("{}{why}", ocw_protocol::NOT_MOVED)
        } else {
            format!("{}{why}", ocw_protocol::STARTS_AT_START)
        };
        self.directed.push((
            conn,
            encode(&server_message(S::DevResult(v1::DevCommandResult {
                ok: false,
                message,
            }))),
        ));
    }

    /// The places riders wait for (their roads are loaded like a rider's).
    pub(super) fn waiting_places(&self) -> impl Iterator<Item = [f64; 2]> + '_ {
        self.waiting_starts.values().map(|w| w.at)
    }

    /// Moves the riders whose roads came, and gives up on those that did
    /// not come in time.
    pub(super) fn settle_starts(&mut self) {
        if self.waiting_starts.is_empty() {
            return;
        }
        let now = self.session_time_s();
        for (conn, w) in std::mem::take(&mut self.waiting_starts) {
            if self.riders.get(&conn) != Some(&w.rider) {
                continue;
            }
            let here = self
                .session
                .network()
                .and_then(|n| n.tile_feed().map(|f| f.has_roads_at(w.at)))
                .unwrap_or(true);
            if !here && now < w.until_s {
                self.waiting_starts.insert(conn, w);
                continue;
            }
            let done = if here {
                self.ask_start(conn, w.rider, w.at, w.restart).map(|_| ())
            } else {
                Err("the roads there did not load in time".into())
            };
            if let Err(e) = done {
                self.not_there(conn, w.rider, &e, w.restart);
            }
        }
    }
}
