//! Tee the apps' filtered tracing events without replacing their usual sinks.
//! Keep a bounded startup tail in memory only in an armed process.

use std::fmt::{self, Write};
use std::sync::atomic::Ordering;

use tracing::{
    Event, Subscriber,
    field::{Field, Visit},
};
use tracing_subscriber::{Layer, layer::Context};

use super::{Payload, STATE};

pub struct LogLayer;

impl<S: Subscriber> Layer<S> for LogLayer {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        let Some(state) = STATE.get() else { return };
        let generation = state.generation.load(Ordering::Acquire);
        let at = state.elapsed_us();
        let meta = event.metadata();
        let mut line = Line(format!("{} {}", meta.level(), meta.target()));
        event.record(&mut line);
        state.send(generation, at, Payload::Log(line.finish()));
    }
}

struct Line(String);

impl Write for Line {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let left = 2048_usize.saturating_sub(self.0.len());
        let n = s.floor_char_boundary(left.min(s.len()));
        self.0.push_str(&s[..n]);
        if n < s.len() {
            return Err(fmt::Error);
        }
        Ok(())
    }
}

impl Visit for Line {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        match field.name() {
            "message" => {
                let _ = write!(self, " {value:?}");
            }
            name if !name.starts_with("log.") => {
                let _ = write!(self, " {name}={value:?}");
            }
            _ => {}
        }
    }
}

impl Line {
    fn finish(self) -> String {
        // Defense in depth. Free-form application logs can still contain
        // personal data, hence the separate opt-in for their text.
        let lower = self.0.to_ascii_lowercase();
        if [
            "token",
            "bearer ",
            "password",
            "authorization",
            "cookie",
            "secret",
            "private key",
            "code=",
            "ocw://",
            "https://",
            "http://",
        ]
        .iter()
        .any(|term| lower.contains(term))
        {
            return "[sensitive log line omitted]".into();
        }
        self.0
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logs_are_bounded_single_lines_and_skip_likely_credentials() {
        assert_eq!(Line("ok\nnext".into()).finish(), "ok next");
        assert!(
            !Line("INFO api: Bearer sample".into())
                .finish()
                .contains("sample")
        );
        let mut line = Line("test".into());
        let _ = write!(line, "{}", "🚲".repeat(2000));
        assert!(line.finish().len() <= 2048);
    }
}
