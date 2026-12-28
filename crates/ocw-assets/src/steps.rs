//! Long builds cut into short steps: a build written as an `async fn` that
//! [`pause`]s every fraction of a millisecond. [`finish`] runs it in one go
//! (every caller that can wait), a background task on its own thread, and a
//! browser – one thread for everything – a few steps a frame ([`Steps`]),
//! so that no frame waits for the whole of it.

use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll, Waker};

/// Hands back to the caller once.
pub fn pause() -> impl Future<Output = ()> + Send {
    let mut paused = false;
    std::future::poll_fn(move |cx| {
        if std::mem::replace(&mut paused, true) {
            return Poll::Ready(());
        }
        cx.waker().wake_by_ref();
        Poll::Pending
    })
}

/// Runs a build to its end without a stop.
pub fn finish<T>(build: impl Future<Output = T>) -> T {
    let mut build = std::pin::pin!(build);
    let mut cx = Context::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(v) = build.as_mut().poll(&mut cx) {
            return v;
        }
    }
}

/// A build taken step by step.
pub struct Steps<T>(Pin<Box<dyn Future<Output = T> + Send>>);

impl<T> Steps<T> {
    pub fn new(build: impl Future<Output = T> + Send + 'static) -> Self {
        Self(Box::pin(build))
    }

    /// The next step; the result with the last one (not to be called
    /// again after it).
    pub fn step(&mut self) -> Option<T> {
        match self
            .0
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
        {
            Poll::Ready(v) => Some(v),
            Poll::Pending => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_build_stops_at_every_pause() {
        let build = || async {
            let mut n = 0;
            for _ in 0..5 {
                pause().await;
                n += 1;
            }
            n
        };
        assert_eq!(finish(build()), 5);
        let mut steps = Steps::new(build());
        let mut count = 1;
        while steps.step().is_none() {
            count += 1;
        }
        assert_eq!(count, 6);
    }
}
