//! *Look around with the phone* in the browser (spec 3.2.9): the
//! page's control and the `deviceorientation` events (`web/ocw-look.js`: a
//! browser gives the sensors only to a page, an iPhone only after a click)
//! as the shared UI's [`OrientationSource`]. The values wait here for the
//! next frame and are printed nowhere.

use std::sync::Mutex;

use bevy::prelude::*;
use ocw_client::look_around::view::{Event, View};
use ocw_client::look_around::{Compass, Reading};
use ocw_ui::look_around::{LookIcon, OrientationSource};

/// More than a frame ever needs: a hidden page draws none.
const WAITING_MAX: usize = 32;

/// What the page said since the last frame.
static SAID: Mutex<Vec<Event>> = Mutex::new(Vec::new());

/// The page's word for what happened (`ocw-look.js`); `values`: alpha,
/// beta, gamma, absolute (0 / 1), the compass's heading and accuracy (NaN:
/// none) and the screen's turn.
pub fn event_of(kind: &str, values: &[f64]) -> Option<Event> {
    Some(match (kind, values) {
        ("on", _) => Event::Started,
        ("off", _) => Event::Stopped,
        ("denied", _) => Event::Denied,
        ("reset", _) => Event::Reset,
        ("read", _) => Event::Read,
        (
            "turn",
            &[
                alpha,
                beta,
                gamma,
                absolute,
                heading_deg,
                accuracy_deg,
                screen,
            ],
        ) => Event::Reading(
            Reading {
                alpha,
                beta,
                gamma,
                absolute: absolute != 0.0,
                compass: (heading_deg.is_finite() && accuracy_deg.is_finite()).then_some(Compass {
                    heading_deg,
                    accuracy_deg,
                }),
            },
            screen,
        ),
        _ => return None,
    })
}

/// `window.ocw.lookEvent(kind, values)`.
pub fn say(kind: &str, values: &[f64]) {
    if let Some(e) = event_of(kind, values)
        && let Ok(mut q) = SAID.lock()
    {
        queue(&mut q, e);
    }
}

fn queue(q: &mut Vec<Event>, e: Event) {
    if matches!(e, Event::Started | Event::Stopped) {
        // In particular, pagehide may suspend frames immediately.
        q.clear();
    } else if q.len() >= WAITING_MAX
        && let Some(i) = q.iter().position(|e| matches!(e, Event::Reading(..)))
    {
        // The oldest reading, never a tap.
        q.remove(i);
    }
    q.push(e);
}

/// The page's control.
struct PageSource;

impl OrientationSource for PageSource {
    fn poll(&mut self) -> Vec<Event> {
        SAID.lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default()
    }
    fn stop(&mut self) {
        crate::here::page_call("ocwLookStop", None);
    }
    fn show(&mut self, json: &str) {
        crate::here::page_call("ocwLookShow", Some(json));
    }
}

pub struct WebLookAroundPlugin;

impl Plugin for WebLookAroundPlugin {
    fn build(&self, app: &mut App) {
        let view = View::default();
        app.insert_resource(LookIcon::new(view, Box::new(PageSource)))
            .add_plugins(ocw_ui::look_around::LookAroundPlugin);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pages_words() {
        assert!(event_of("on", &[]) == Some(Event::Started));
        assert!(event_of("denied", &[]) == Some(Event::Denied));
        assert!(event_of("nonsense", &[]).is_none());
        assert!(event_of("turn", &[1.0, 2.0]).is_none(), "too short");
        let Some(Event::Reading(r, screen)) =
            event_of("turn", &[10.0, 80.0, 3.0, 0.0, 250.0, 15.0, 90.0])
        else {
            panic!("a reading");
        };
        assert_eq!((r.alpha, r.beta, r.gamma, screen), (10.0, 80.0, 3.0, 90.0));
        assert!(!r.absolute && r.compass.unwrap().heading_deg == 250.0);
        let nan = f64::NAN;
        let Some(Event::Reading(r, _)) = event_of("turn", &[10.0, 80.0, 3.0, 1.0, nan, nan, 0.0])
        else {
            panic!("a reading");
        };
        assert!(r.absolute && r.compass.is_none());
    }

    #[test]
    fn a_page_without_frames_keeps_its_taps() {
        let mut got = Vec::new();
        queue(&mut got, Event::Started);
        for _ in 0..200 {
            let e = event_of("turn", &[0.0, 90.0, 0.0, 1.0, f64::NAN, f64::NAN, 0.0]).unwrap();
            queue(&mut got, e);
        }
        assert_eq!(got.len(), WAITING_MAX);
        assert!(got[0] == Event::Started);
        queue(&mut got, Event::Stopped);
        assert!(got == [Event::Stopped]);
    }
}
