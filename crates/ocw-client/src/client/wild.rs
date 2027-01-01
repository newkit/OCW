//! A wild rider has a position, not an itinerary. Keep the physics frame
//! under the wheels, suspend route progress and discard planned turns.

use super::{ClientCore, RidePath, RiderId, RiderState, RingRule, v1};
use std::sync::Arc;

impl ClientCore {
    /// The same rule as the authoritative session, including the start pen.
    /// An older host that did not send a rule has not given permission.
    pub fn wild_allowed(&self) -> bool {
        self.event_info()
            .is_none_or(|e| e.phase == ocw_sim::EventPhase::Finished || e.allow_wild)
    }

    pub(super) fn wild_denial(&self) -> Option<&'static str> {
        let recent = self
            .wild_denied_at
            .is_some_and(|at| self.clock_s - at < 3.0);
        (recent && !self.wild_allowed()).then_some("Wild mode is disabled by the event host")
    }

    /// Actual state after a key, gamepad or console request.
    pub fn wild_status(&self) -> &'static str {
        if self.wild {
            "wild mode on"
        } else if !self.wild_allowed() {
            "wild mode disabled by the event host"
        } else {
            "wild mode off"
        }
    }

    /// Autodrive can take a moment to return to the road. Until then the
    /// server is still using the wild rider's physical reference.
    pub fn guidance_suspended(&self) -> bool {
        self.wild || self.wild_return || self.rejoin_road.is_some()
    }

    pub(super) fn clear_guidance_inputs(&mut self) {
        self.sync.turn_copy = None;
        self.sync.sent_turns.clear();
        self.sync.missed_turn = None;
        self.ring_out.clear();
        self.steer_sent = None;
        self.sync.steer_copy = None;
        if let Some(fr) = &mut self.free {
            fr.choice = None;
            fr.turn_sent = None;
            fr.locked = None;
            fr.junction_note = None;
            fr.pending_reset = None;
        }
    }

    /// Mirror the server's change immediately, without waiting for a turn
    /// acknowledgement. The original course is retained only for leaving
    /// wild mode. An incoming reset will confirm the resumed road.
    pub(super) fn switch_guidance(&mut self, suspend: bool) {
        if suspend {
            self.event.suspend_course();
        }
        self.clear_guidance_inputs();
        let st = self.predictor.state();
        let rule = self.ring_rule();
        let Some(fr) = &mut self.free else { return };
        let Some(own) = &mut fr.own else { return };
        let p = Arc::make_mut(own);
        if suspend {
            fr.route_left = p.route_state_before(st.distance);
            p.change_guidance(st.distance, st.speed, None, None, RingRule::default());
        } else {
            p.change_guidance(
                st.distance,
                st.speed,
                fr.plan.clone(),
                // The server will confirm this transition with a reset.
                // Keep the seed for that reset only.
                fr.route_left,
                rule,
            );
        }
    }

    /// A start formation or restart replaces the old place and all saved
    /// input. Closing an already-open menu must not undo the reset.
    pub(super) fn reset_wild(&mut self) {
        self.clear_guidance_inputs();
        self.wild = false;
        self.wild_return = false;
        self.rejoin_road = None;
        self.menu_hold = None;
        self.wild_denied_at = None;
        self.predictor.set_wild(false);
        self.predictor.set_off_road(None);
        self.sync.inputs.clear();
        if let Some(fr) = &mut self.free {
            fr.route_left = None;
        }
    }

    pub(super) fn reset_for_formation(&mut self) {
        let path = self.free.as_mut().and_then(|f| f.pending_reset.take());
        self.reset_wild();
        if let Some(path) = path {
            self.on_path(&path);
        }
    }

    /// Reconstruct the physical road frame from the current position. This
    /// also covers late joins, reversals, a road joined from the terrain and
    /// a streamed road that was missing when the last snapshot arrived.
    /// In steady state the path is shared and this only checks its anchor.
    pub(super) fn wild_position(&mut self, id: RiderId, state: RiderState, pos: v1::WildPosition) {
        let own = Some(id) == self.rider_id;
        // A pre-exit snapshot can arrive after the ordinary path reset.
        if own && !(self.wild || self.wild_return) {
            return;
        }
        let Some(fr) = &mut self.free else { return };
        let Some(edge) = pos
            .edge_id
            .and_then(|key| fr.net.edge_index(ocw_world::graph::EdgeId(key)))
        else {
            return;
        };
        let d = state.distance;
        let offset = f64::from(pos.offset_cm) / 100.0;
        let current = if own {
            fr.own.as_ref()
        } else {
            fr.others.get(&id)
        };
        let entering = !own && fr.wild_others.insert(id);
        if let Some(path) = current
            && let Some((e, forward, m)) = path.locate(d)
            && (e, forward) == (edge, pos.forward)
            && (m - offset).abs() < 0.1
        {
            // Other riders have no local prediction to extend their frame.
            if !own && let Some(p) = fr.others.get_mut(&id) {
                if entering {
                    Arc::make_mut(p).change_guidance(
                        d,
                        state.speed,
                        None,
                        None,
                        RingRule::default(),
                    );
                } else if p.needs_extend(d, state.speed, 0.0, &mut |j| j.default) {
                    Arc::make_mut(p).extend_at_speed(d, state.speed, &mut |j| j.default);
                }
            }
            return;
        }
        let len = fr.net.geometry(edge).length();
        let along = if pos.forward { offset } else { len - offset };
        // Start at the vertex, even when travelling backwards or when less
        // than a metre remains on the edge. Distance is the rider's odometer.
        let mut path = RidePath::start(
            fr.net.clone(),
            edge,
            if pos.forward { 0.0 } else { len },
            pos.forward,
            d - along,
            0,
        );
        path.extend_at_speed(d, state.speed, &mut |j| j.default);
        let path = Arc::new(path);
        if own {
            if let Some(old) = fr.own.replace(path.clone()) {
                self.own_path_turned(&old, &path);
            }
        } else {
            fr.awaiting.remove(&id);
            fr.others.insert(id, path);
            self.others.forget_history(id);
            self.others_offset.remove(&id);
        }
    }
}
