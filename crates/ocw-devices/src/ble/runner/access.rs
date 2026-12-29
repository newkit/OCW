//! Optional permission to change resistance. A connection can deliver
//! readings before the rider opts in. A button from an old connection
//! must never enable writes on a new one.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;
use web_time::Instant;

use crate::gatt::{ftms, uuids};

/// FTMS can withdraw control between commands (Fitness Machine Status,
/// 0xff) or reject a command with Control Not Permitted. Other status
/// changes, such as a new target power, do not revoke the rider's grant.
fn permission_lost(characteristic: u16, value: &[u8]) -> bool {
    match characteristic {
        uuids::FITNESS_MACHINE_STATUS => value.first() == Some(&0xff),
        uuids::FITNESS_MACHINE_CONTROL_POINT => ftms::ControlResponse::parse(value)
            .is_ok_and(|r| r.result == ftms::ResultCode::ControlNotPermitted),
        _ => false,
    }
}

/// A guarded reading older than this cannot authorize resistance changes.
pub const STALE_AFTER: Duration = Duration::from_secs(5);
static NEXT: AtomicU32 = AtomicU32::new(1);

/// Read by the page. Only the current button can grant or withdraw access.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ControlStatus {
    pub token: u32,
    pub ready: bool,
    pub allowed: bool,
    pub refused: bool,
}

#[derive(Default)]
struct State {
    status: ControlStatus,
    visible: bool,
    connected: bool,
    trainer: bool,
    power: Option<Instant>,
}

impl State {
    fn reset(&mut self) {
        self.power = None;
        self.status = ControlStatus {
            token: NEXT.fetch_add(1, Ordering::Relaxed),
            ..Default::default()
        };
    }

    fn expire(&mut self, now: Instant) {
        if self
            .power
            .is_some_and(|at| now.duration_since(at) >= STALE_AFTER)
        {
            self.reset();
        }
    }
}

/// One per guarded device. Only a trainer chosen as such can be armed.
/// A power meter that also exposes a control point stays read-only.
pub struct TrainerAccess {
    state: Mutex<State>,
}

impl TrainerAccess {
    pub fn new(trainer: bool) -> Self {
        Self {
            state: Mutex::new(State {
                trainer,
                visible: true,
                ..Default::default()
            }),
        }
    }

    pub fn status(&self) -> Option<ControlStatus> {
        let mut s = self.state.lock().expect("not poisoned");
        s.expire(Instant::now());
        (s.trainer && s.connected).then_some(s.status)
    }

    /// Only a live, controllable trainer with fresh power can be enabled.
    pub fn set_allowed(&self, token: u32, allow: bool) -> bool {
        let mut s = self.state.lock().expect("not poisoned");
        s.expire(Instant::now());
        if !s.trainer || !s.connected || s.status.token != token || !s.status.ready {
            return false;
        }
        if allow {
            s.status.allowed = true;
            s.status.refused = false;
        } else {
            s.reset();
        }
        true
    }

    /// Revoke on a device switch or when the page leaves the foreground.
    /// Always wait for a new sample after returning.
    pub fn foreground(&self, visible: bool) {
        let mut s = self.state.lock().expect("not poisoned");
        if !visible || !s.visible {
            s.reset();
        }
        s.visible = visible;
    }

    /// The same physical trainer may also be chosen as a power meter.
    /// Keep a single GATT connection and require a fresh opt-in after
    /// either change of role.
    pub fn select_trainer(&self, trainer: bool) {
        let mut s = self.state.lock().expect("not poisoned");
        if s.trainer != trainer {
            s.trainer = trainer;
            s.reset();
        }
    }

    pub fn disconnect(&self) {
        let mut s = self.state.lock().expect("not poisoned");
        s.connected = false;
        s.reset();
    }

    pub fn revoke(&self) {
        self.state.lock().expect("not poisoned").reset();
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn visible(&self) -> bool {
        self.state.lock().expect("not poisoned").visible
    }

    pub(super) fn connect(&self, control: bool) -> Connection<'_> {
        let mut s = self.state.lock().expect("not poisoned");
        s.connected = control;
        s.reset();
        Connection(self)
    }

    pub(super) fn power(&self, now: Instant) {
        let mut s = self.state.lock().expect("not poisoned");
        s.expire(now);
        if s.trainer && s.connected && s.visible {
            s.power = Some(now);
            s.status.ready = true;
        }
    }

    /// Consume explicit denials before the protocol can try to reclaim control.
    pub(crate) fn revoke_if_lost(&self, characteristic: u16, value: &[u8]) -> bool {
        if !permission_lost(characteristic, value) {
            return false;
        }
        self.refused();
        true
    }

    pub(super) fn refused(&self) {
        let mut s = self.state.lock().expect("not poisoned");
        if s.status.allowed {
            s.reset();
            s.status.refused = true;
            drop(s);
            tracing::warn!("trainer control refused or lost; waiting for rider approval");
        }
    }
}

pub(super) struct Connection<'a>(&'a TrainerAccess);

impl Drop for Connection<'_> {
    fn drop(&mut self) {
        self.0.disconnect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_permission_loss_withdraws_control_between_targets() {
        let cp = uuids::FITNESS_MACHINE_CONTROL_POINT;
        let status = uuids::FITNESS_MACHINE_STATUS;
        assert!(permission_lost(cp, &[0x80, 5, 5]));
        assert!(permission_lost(status, &[0xff]));
        assert!(!permission_lost(cp, &[0x80, 5, 1]));
        assert!(!permission_lost(cp, &[0x80, 5]));
        assert!(!permission_lost(status, &[0x08, 0xff, 0]));
        assert!(!permission_lost(status, &[]));
        assert!(!permission_lost(uuids::INDOOR_BIKE_DATA, &[0xff]));
    }

    #[test]
    fn permission_requires_fresh_telemetry_and_expires_even_if_the_page_slept() {
        let a = TrainerAccess::new(true);
        let link = a.connect(true);
        let token = a.status().unwrap().token;
        assert!(!a.set_allowed(token, true));
        let now = Instant::now();
        a.power(now);
        assert!(a.set_allowed(token, true));
        a.power(now + STALE_AFTER);
        assert!(!a.status().unwrap().allowed);
        assert!(!a.set_allowed(token, true));
        let fresh = a.status().unwrap().token;
        assert!(a.set_allowed(fresh, true));
        a.foreground(false);
        a.power(now);
        a.foreground(true);
        assert!(!a.status().unwrap().ready);
        a.power(now);
        assert!(!a.set_allowed(fresh, true));
        drop(link);
        assert_eq!(a.status(), None);
        let _link = a.connect(true);
        a.power(now);
        assert!(!a.set_allowed(fresh, true));
        assert!(!a.status().unwrap().allowed);
    }

    #[test]
    fn using_a_trainer_as_a_meter_withdraws_its_grant() {
        let a = TrainerAccess::new(true);
        let _link = a.connect(true);
        a.power(Instant::now());
        let token = a.status().unwrap().token;
        assert!(a.set_allowed(token, true));
        a.select_trainer(false);
        a.power(Instant::now());
        assert_eq!(a.status(), None);
        a.select_trainer(true);
        assert!(!a.status().unwrap().ready);
        a.power(Instant::now());
        assert!(!a.set_allowed(token, true));
        assert!(!a.status().unwrap().allowed);
    }

    #[test]
    fn a_sensor_or_a_trainer_without_a_control_point_is_read_only() {
        for (trainer, control) in [(false, true), (true, false)] {
            let a = TrainerAccess::new(trainer);
            let _link = a.connect(control);
            a.power(Instant::now());
            assert_eq!(a.status(), None);
        }
    }
}
