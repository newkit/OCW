//! Long work in slices between the frames (spec 14I *The start on a
//! standalone headset*). The browser has one thread: a task of its pool
//! runs whole between two frames, and a tile's meshes – about 1.2 s on a
//! Quest 3 – hold every frame meanwhile. Such work therefore pauses
//! between its parts ([`Turn::pause`]) and goes on when a frame gives it
//! the next slice ([`Turns::grant`]). One piece of work runs at a time,
//! the one that asked first (the nearest tile), so tiles come one after
//! the other instead of all at the end.
//!
//! On the desktop the same work runs on the task pool's threads and never
//! pauses ([`Turn::none`], [`at_once`]).

use std::collections::BTreeMap;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use bevy::platform::time::Instant;

#[derive(Default)]
struct State {
    next: u64,
    /// The work under way, by its number; its waker while it pauses.
    waiting: BTreeMap<u64, Option<Waker>>,
    /// The slice granted by the frame and not begun yet.
    granted: Option<Duration>,
    /// The slice of the last frame.
    last: Duration,
    /// The end of the slice that runs.
    until: Option<Instant>,
    /// When the frame gave its slice, when the work began on it (until it
    /// paused or was done) and how long it took.
    frame: Option<Instant>,
    began: Option<Instant>,
    worked: Duration,
}

impl State {
    /// The work of this frame pauses or is done.
    fn stop(&mut self) {
        if let Some(b) = self.began.take() {
            self.worked += b.elapsed();
        }
    }

    /// How long the last frame took without the work.
    fn own_frame(&self) -> Duration {
        self.frame
            .map_or(Duration::ZERO, |f| f.elapsed().saturating_sub(self.worked))
    }
}

/// The slice while the work comes first: `least`, on a device whose frames
/// are slow themselves twice as long as the frame, so that at least two
/// thirds of the time go into the work (frames of 2 s with slices of 0.4 s
/// made such a start longer than one long frame) …
fn share(own_frame: Duration, least: Duration) -> Duration {
    (own_frame * 2).clamp(least, LONGEST_SLICE.max(least))
}
/// … and at most this.
const LONGEST_SLICE: Duration = Duration::from_secs(3);

/// Hands out the slices, one per frame.
#[derive(Clone, Default)]
pub struct Turns(Arc<Mutex<State>>);

impl std::fmt::Debug for Turns {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Turns")
    }
}

impl Turns {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().expect("not poisoned")
    }

    /// New work; it goes behind the work that is there.
    pub fn work(&self) -> Turn {
        let mut s = self.state();
        let id = s.next;
        s.next += 1;
        s.waiting.insert(id, None);
        Turn(Some((self.clone(), id)))
    }

    /// A slice of `slice` for the first work waiting: called once a frame.
    pub fn grant(&self, slice: Duration) {
        self.give(|_| slice);
    }

    /// The same for work that comes before the frames: at least `least`,
    /// longer where the frames themselves are slow ([`share`]).
    pub fn grant_most(&self, least: Duration) {
        self.give(|s| share(s.own_frame(), least));
    }

    /// The slice the last frame gave.
    pub fn last_slice(&self) -> Duration {
        self.state().last
    }

    /// How much work is under way: it goes on one after the other, so one
    /// less is the first in the row done.
    #[cfg(test)]
    pub(crate) fn waiting(&self) -> usize {
        self.state().waiting.len()
    }

    fn give(&self, slice: impl Fn(&State) -> Duration) {
        let mut s = self.state();
        s.stop();
        s.last = slice(&s);
        s.granted = Some(s.last);
        s.until = None;
        s.worked = Duration::ZERO;
        s.frame = Some(Instant::now());
        wake_first(s);
    }
}

fn wake_first(mut s: std::sync::MutexGuard<'_, State>) {
    let first = s.waiting.values_mut().next().and_then(Option::take);
    drop(s);
    if let Some(w) = first {
        w.wake();
    }
}

/// One piece of work's place in the row.
pub struct Turn(Option<(Turns, u64)>);

impl Turn {
    /// Work that never pauses.
    pub fn none() -> Self {
        Self(None)
    }

    /// Goes on at once while the slice lasts, else in a later frame.
    pub async fn pause(&self) {
        std::future::poll_fn(|cx| self.poll(cx)).await;
    }

    fn poll(&self, cx: &mut Context<'_>) -> Poll<()> {
        let Some((turns, id)) = &self.0 else {
            return Poll::Ready(());
        };
        let mut s = turns.state();
        if s.waiting.keys().next() == Some(id) {
            // The slice begins when the work does, not when it was granted
            // (the rest of the frame comes in between).
            if let Some(slice) = s.granted.take() {
                let now = Instant::now();
                s.until = Some(now + slice);
                s.began = Some(now);
            }
            if s.until.is_some_and(|t| Instant::now() < t) {
                return Poll::Ready(());
            }
            s.stop();
        }
        s.waiting.insert(*id, Some(cx.waker().clone()));
        Poll::Pending
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        if let Some((turns, id)) = &self.0 {
            let mut s = turns.state();
            s.waiting.remove(id);
            if s.waiting.is_empty() {
                s.stop();
            }
            // The next one may use what is left of the slice.
            wake_first(s);
        }
    }
}

/// Runs work that never pauses ([`Turn::none`]) to its end.
pub fn at_once<T>(work: impl Future<Output = T>) -> T {
    let mut work = std::pin::pin!(work);
    match work.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(v) => v,
        Poll::Pending => unreachable!("work without a turn never pauses"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::pin::Pin;

    type Work = Pin<Box<dyn Future<Output = ()>>>;

    fn poll(w: &mut Work) -> bool {
        w.as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_ready()
    }

    /// Three tiles of five parts: nothing runs without a grant, one part a
    /// frame with a slice of nothing … a long slice runs on, the first
    /// asked is done first, and a dropped one makes room.
    #[test]
    fn one_slice_a_frame_the_first_asked_first() {
        let turns = Turns::default();
        let done = Arc::new(Mutex::new(Vec::new()));
        let mut tiles: Vec<Work> = (0..3)
            .map(|t| {
                let (turn, done) = (turns.work(), done.clone());
                Box::pin(async move {
                    for part in 0..5 {
                        turn.pause().await;
                        done.lock().unwrap().push((t, part));
                        std::thread::sleep(Duration::from_millis(2));
                    }
                }) as Work
            })
            .collect();
        let frame = |tiles: &mut Vec<Work>| {
            tiles.retain_mut(|t| !poll(t));
            done.lock().unwrap().len()
        };
        assert_eq!(frame(&mut tiles), 0, "no slice yet");
        turns.grant(Duration::from_millis(1));
        assert_eq!(frame(&mut tiles), 1, "one part, then the slice is over");
        assert_eq!(frame(&mut tiles), 1);
        // The second tile goes (the rider teleported).
        drop(tiles.remove(1));
        turns.grant(Duration::from_secs(60));
        assert_eq!(frame(&mut tiles), 10);
        assert!(tiles.is_empty());
        let order: Vec<i32> = done.lock().unwrap().iter().map(|d| d.0).collect();
        assert_eq!(order, [0, 0, 0, 0, 0, 2, 2, 2, 2, 2]);
    }

    /// Slow frames get longer slices, the work's own time not counted in
    /// them; quick ones keep the least.
    #[test]
    fn a_slow_frame_gives_a_longer_slice() {
        let ms = Duration::from_millis;
        assert_eq!(share(ms(120), ms(400)), ms(400));
        assert_eq!(share(ms(900), ms(400)), ms(1800));
        assert_eq!(share(ms(9000), ms(400)), LONGEST_SLICE);

        let turns = Turns::default();
        let turn = turns.work();
        let mut work: Work = Box::pin(async move {
            loop {
                turn.pause().await;
                std::thread::sleep(ms(30));
            }
        });
        turns.grant_most(ms(1));
        assert_eq!(turns.state().granted, Some(ms(1)), "no frame known yet");
        assert!(!poll(&mut work));
        std::thread::sleep(ms(5));
        let s = turns.state();
        let (own, all) = (s.own_frame(), s.frame.unwrap().elapsed());
        drop(s);
        assert!(own >= ms(5) && own + ms(29) <= all, "{own:?} of {all:?}");
        turns.grant_most(ms(1));
        assert!(turns.state().granted.unwrap() >= ms(10));
    }

    #[test]
    fn work_without_a_turn_never_pauses() {
        let turn = Turn::none();
        assert_eq!(
            at_once(async {
                turn.pause().await;
                7
            }),
            7
        );
    }
}
