//! The app's own log kept in memory, for the log panel in the headset
//! (spec 14I *The log in VR*) where there is no page to keep it: the desktop
//! app gives [`layer`] to Bevy's `LogPlugin` and [`tail`] to the panel
//! ([`crate::vr_log::VrLogSource`]). The lines are the page log's
//! (`"+  12.345 W text"`), so the panel reads both the same way. Every line
//! the log filter lets through is kept (also the frame profile's `prof`
//! lines), the newest [`KEPT`].

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use bevy::log::BoxedLayer;
use bevy::log::tracing::field::{Field, Visit};
use bevy::log::tracing::{Event, Level, Subscriber};
use bevy::log::tracing_subscriber::Layer;
use bevy::log::tracing_subscriber::layer::Context;
use bevy::platform::time::Instant;
use bevy::prelude::App;

use crate::vr_log::LogTail;

/// Lines kept (the oldest leave first).
pub const KEPT: usize = 2000;
/// A longer line is cut (the panel shows three rows of it anyway).
pub const LINE_CHARS: usize = 600;

/// The lines, and what has been counted.
#[derive(Debug, Default)]
pub struct LogRing {
    lines: VecDeque<String>,
    added: u64,
    errors: usize,
    warnings: usize,
}

impl LogRing {
    /// A line logged `secs` after the start. Warnings and errors say where
    /// they come from.
    pub fn push(&mut self, secs: f64, level: Level, target: &str, message: &str) {
        let (letter, from) = if level == Level::ERROR {
            self.errors += 1;
            ("E", true)
        } else if level == Level::WARN {
            self.warnings += 1;
            ("W", true)
        } else if level == Level::INFO {
            ("I", false)
        } else {
            ("D", false)
        };
        let mut line = format!("+{secs:8.3} {letter} ");
        if from {
            let _ = write!(line, "{target}: ");
        }
        line.push_str(message);
        if let Some((at, _)) = line.char_indices().nth(LINE_CHARS) {
            line.truncate(at);
            line.push('…');
        }
        if self.lines.len() == KEPT {
            self.lines.pop_front();
        }
        self.lines.push_back(line);
        self.added += 1;
    }

    /// `count` lines ending `back` lines before the newest, oldest first.
    pub fn tail(&self, count: usize, back: usize) -> LogTail {
        let end = self.lines.len() - back.min(self.lines.len());
        LogTail {
            added: self.added,
            kept: self.lines.len(),
            errors: self.errors,
            warnings: self.warnings,
            lines: self
                .lines
                .range(end.saturating_sub(count)..end)
                .cloned()
                .collect(),
        }
    }
}

/// The app's one log.
fn ring() -> MutexGuard<'static, LogRing> {
    static RING: OnceLock<Mutex<LogRing>> = OnceLock::new();
    RING.get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// The app's log, as [`crate::vr_log::VrLogSource`] asks for it.
pub fn tail(count: usize, back: usize) -> LogTail {
    ring().tail(count, back)
}

/// The layer that keeps the lines.
#[derive(Debug, Clone, Copy)]
pub struct RingLayer {
    start: Instant,
}

impl Default for RingLayer {
    fn default() -> Self {
        Self {
            start: Instant::now(),
        }
    }
}

/// For `bevy::log::LogPlugin::custom_layer`.
pub fn layer(_app: &mut App) -> Option<BoxedLayer> {
    Some(Box::new(RingLayer::default()))
}

impl<S: Subscriber> Layer<S> for RingLayer {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        let mut fields = Fields::default();
        event.record(&mut fields);
        let meta = event.metadata();
        // A `log` crate record (wgpu and others) carries its own target.
        let target = fields.log_target.as_deref().unwrap_or(meta.target());
        let secs = self.start.elapsed().as_secs_f64();
        let message = format!("{}{}", fields.message, fields.rest);
        ring().push(secs, *meta.level(), target, &message);
    }
}

/// An event's message and its other fields.
#[derive(Default)]
struct Fields {
    message: String,
    rest: String,
    log_target: Option<String>,
}

impl Visit for Fields {
    fn record_str(&mut self, field: &Field, value: &str) {
        match field.name() {
            "message" => self.message.push_str(value),
            "log.target" => self.log_target = Some(value.to_string()),
            name if name.starts_with("log.") => {}
            name => {
                let _ = write!(self.rest, " {name}={value}");
            }
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        match field.name() {
            "message" => {
                let _ = write!(self.message, "{value:?}");
            }
            name if name.starts_with("log.") => {}
            name => {
                let _ = write!(self.rest, " {name}={value:?}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vr_log::{Level as Shown, parse_line};

    #[test]
    fn the_lines_are_the_panels_with_their_levels() {
        let mut r = LogRing::default();
        r.push(
            1.0,
            Level::INFO,
            "ocw_ui::profile",
            "prof gpu ms/frame: 7.1",
        );
        r.push(2.0, Level::WARN, "wgpu_hal::vulkan", "slow");
        r.push(3.25, Level::ERROR, "ocw_desktop::vr", "lost");
        r.push(4.0, Level::DEBUG, "ocw_desktop", "detail");
        let t = r.tail(10, 0);
        assert_eq!((t.added, t.kept, t.errors, t.warnings), (4, 4, 1, 1));
        let rows: Vec<_> = t.lines.iter().map(|l| parse_line(l)).collect();
        assert_eq!(rows[0].level, Shown::Info);
        assert_eq!(rows[0].text, "1.0 I prof gpu ms/frame: 7.1");
        assert_eq!(rows[1].level, Shown::Warning);
        assert_eq!(rows[1].text, "2.0 W wgpu_hal::vulkan: slow");
        assert_eq!(rows[2].level, Shown::Error);
        assert_eq!(rows[2].text, "3.2 E ocw_desktop::vr: lost");
        assert_eq!(rows[3].level, Shown::Debug);
    }

    #[test]
    fn only_the_newest_lines_are_kept_and_the_tail_scrolls() {
        let mut r = LogRing::default();
        for i in 0..KEPT + 5 {
            r.push(0.0, Level::INFO, "t", &format!("line {i}"));
        }
        let t = r.tail(2, 0);
        assert_eq!((t.added, t.kept), (KEPT as u64 + 5, KEPT));
        assert!(t.lines[1].ends_with(&format!("line {}", KEPT + 4)));
        let t = r.tail(2, 10);
        assert!(t.lines[1].ends_with(&format!("line {}", KEPT - 6)));
        // Past the oldest: nothing.
        assert!(r.tail(2, KEPT + 100).lines.is_empty());
        assert!(r.tail(3, KEPT - 1).lines[0].ends_with("line 5"));
    }

    #[test]
    fn a_very_long_line_is_cut() {
        let mut r = LogRing::default();
        r.push(0.0, Level::INFO, "t", &"ä".repeat(5000));
        let line = &r.tail(1, 0).lines[0];
        assert_eq!(line.chars().count(), LINE_CHARS + 1);
        assert!(line.ends_with('…'));
    }
}
