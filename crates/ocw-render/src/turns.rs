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
    /// The end of the slice that runs.
    until: Option<Instant>,
}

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
        let mut s = self.state();
        s.granted = Some(slice);
        s.until = None;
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
                s.until = Some(Instant::now() + slice);
            }
            if s.until.is_some_and(|t| Instant::now() < t) {
                return Poll::Ready(());
            }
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
