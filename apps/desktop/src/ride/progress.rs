//! How far a ride's load is, for the start room's loading strip (spec
//! 3.2.8 stage 2). The loading thread carries its [`Progress`]
//! ([`with`]); what loads says its step where it runs ([`step`],
//! [`blocks`], [`tiles`]) without passing it through every function. A
//! number is shown only where the load counts something: the bytes of the
//! road blocks, the first map tiles.
//!
//! A load that runs cannot be stopped from outside: *Cancel* sets
//! [`Progress::cancel`], the app takes no result any more, and the load
//! gives up at its next check ([`go_on`]) – over the network at once: its
//! requests carry [`http`]. [`Gate`] keeps it at one such
//! left-over: a third load waits until one of the two has ended.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use ocw_worldstore::http::{HttpConfig, Unasked};

/// What the load does now.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Step {
    pub text: String,
    /// How far this step is (0 – 1), where it is counted.
    pub fraction: Option<f32>,
}

/// One load's progress, shared by its thread and the app.
#[derive(Debug, Clone, Default)]
pub struct Progress {
    step: Arc<Mutex<Step>>,
    cancelled: Arc<AtomicBool>,
    /// A load nobody pressed for ([`super::ahead`]): what it may fetch.
    unasked: Option<Unasked>,
}

impl Progress {
    /// Of a load nobody pressed for.
    pub fn unasked(may: Unasked) -> Self {
        Self {
            unasked: Some(may),
            ..Self::default()
        }
    }

    /// The rider pressed *Ride*: the load goes on without a limit.
    pub fn ask(&self) {
        if let Some(u) = &self.unasked {
            u.ask();
        }
    }

    pub fn now(&self) -> Step {
        self.step.lock().expect("not poisoned").clone()
    }

    fn set(&self, text: &str, fraction: Option<f32>) {
        *self.step.lock().expect("not poisoned") = Step {
            text: text.to_owned(),
            fraction,
        };
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }
}

thread_local! {
    static NOW: RefCell<Option<Progress>> = const { RefCell::new(None) };
}

/// Runs the load `f` on this thread with `p` as its progress.
pub fn with<T>(p: &Progress, f: impl FnOnce() -> T) -> T {
    NOW.with(|n| *n.borrow_mut() = Some(p.clone()));
    let out = f();
    NOW.with(|n| *n.borrow_mut() = None);
    out
}

fn say(text: &str, fraction: Option<f32>) {
    NOW.with(|n| {
        if let Some(p) = n.borrow().as_ref() {
            p.set(text, fraction);
        }
    });
}

/// A step that counts nothing.
pub fn step(text: &str) {
    say(text, None);
}

/// The road blocks of a streamed world: the bytes read of those wanted;
/// all read, they are joined into one network (nothing to count).
pub fn blocks(b: &ocw_worldstore::stream::grid::BlockProgress) {
    if b.done > 0 && b.done == b.wanted.len() {
        return step("preparing the roads");
    }
    let f = (b.wanted_bytes > 0).then(|| (b.done_bytes as f64 / b.wanted_bytes as f64) as f32);
    say("loading roads", f);
}

/// The map tiles round the start: `done` of `all`.
pub fn tiles(done: usize, all: usize) {
    say(
        "loading the map round the start",
        (all > 0).then(|| done as f32 / all as f32),
    );
}

/// `Err` once the rider cancelled this load.
pub fn go_on() -> Result<(), String> {
    let off = NOW.with(|n| n.borrow().as_ref().is_some_and(Progress::is_cancelled));
    if off { Err(CANCELLED.into()) } else { Ok(()) }
}

/// The network of this thread's load: its requests end once the rider
/// cancels it, and before the press they fetch no more than they may. They
/// stay with the ride's stream; a load whose ride came is not cancelled any
/// more.
pub fn http() -> HttpConfig {
    NOW.with(|n| {
        let n = n.borrow();
        HttpConfig {
            stop: n.as_ref().map(|p| p.cancelled.clone()),
            unasked: n.as_ref().and_then(|p| p.unasked.clone()),
            ..HttpConfig::default()
        }
    })
}

/// Whether nobody pressed for this thread's load yet: it may wait for the
/// press as long as the rider is in the room.
pub fn unasked() -> bool {
    NOW.with(|n| {
        let n = n.borrow();
        n.as_ref()
            .and_then(|p| p.unasked.as_ref())
            .is_some_and(|u| !u.asked())
    })
}

/// What a cancelled load answers (nobody reads it).
pub const CANCELLED: &str = "cancelled";

/// The loads that run: the one the rider waits for and one cancelled.
pub const LOADS: usize = 2;

/// At most [`LOADS`] loads at a time.
#[derive(Debug, Clone, Default, bevy::prelude::Resource)]
pub struct Gate(Arc<(Mutex<usize>, Condvar)>);

/// A place in the [`Gate`], free again when dropped.
#[derive(Debug)]
pub struct Pass(Gate);

impl Drop for Pass {
    fn drop(&mut self) {
        // (Also after a load that panicked.)
        *self.0.0.0.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
        self.0.0.1.notify_all();
    }
}

impl Gate {
    /// Waits for a place; `None` when `p` was cancelled meanwhile.
    pub fn enter(&self, p: &Progress) -> Option<Pass> {
        let (count, changed) = &*self.0;
        let mut n = count.lock().unwrap_or_else(|e| e.into_inner());
        while *n >= LOADS {
            p.set("waiting for the cancelled ride to stop loading", None);
            if p.is_cancelled() {
                return None;
            }
            n = changed
                .wait_timeout(n, Duration::from_millis(50))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        if p.is_cancelled() {
            return None;
        }
        *n += 1;
        p.set("starting", None);
        Some(Pass(self.clone()))
    }

    /// How many loads run now.
    #[cfg(test)]
    pub fn running(&self) -> usize {
        *self.0.0.lock().unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_step_is_the_loading_threads_own() {
        let p = Progress::default();
        step("nobody listens");
        assert!(http().stop.is_none() && http().unasked.is_none());
        assert_eq!(p.now(), Step::default());
        with(&p, || {
            step("preparing the roads");
            assert_eq!(p.now().text, "preparing the roads");
            assert_eq!(p.now().fraction, None);
            tiles(3, 4);
            assert_eq!(p.now().fraction, Some(0.75));
            tiles(0, 0);
            assert_eq!(p.now().fraction, None, "nothing to count");
            let mut b = ocw_worldstore::stream::grid::BlockProgress {
                wanted: vec![0, 1, 2],
                wanted_bytes: 200,
                done: 2,
                done_bytes: 124,
                ..Default::default()
            };
            blocks(&b);
            assert_eq!(p.now().text, "loading roads");
            assert!((p.now().fraction.unwrap() - 0.62).abs() < 1e-6);
            b.done = 3;
            blocks(&b);
            assert_eq!(p.now().text, "preparing the roads");
            assert_eq!(p.now().fraction, None);
            assert!(go_on().is_ok());
            let stop = http().stop.unwrap();
            assert!(!stop.load(Ordering::Relaxed));
            p.cancel();
            assert!(stop.load(Ordering::Relaxed));
            assert!(go_on().is_err());
        });
        assert!(go_on().is_ok(), "the next load on this thread");
    }

    #[test]
    fn a_third_load_waits_for_one_of_two() {
        let gate = Gate::default();
        let p = Progress::default();
        let a = gate.enter(&p).unwrap();
        let _b = gate.enter(&p).unwrap();
        let third = Progress::default();
        let waits = std::thread::spawn({
            let (gate, third) = (gate.clone(), third.clone());
            move || gate.enter(&third).is_some()
        });
        while !third.now().text.contains("waiting") {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(gate.running(), 2);
        // A cancelled one gives up without loading.
        let off = Progress::default();
        off.cancel();
        assert!(gate.enter(&off).is_none());
        drop(a);
        assert!(waits.join().unwrap());
    }
}
