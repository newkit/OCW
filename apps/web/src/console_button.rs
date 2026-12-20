//! The console button of the ride's top-left row (spec 14 Phase 10, 10G
//! *The console button*): a third button right of ☰ and the eye that
//! opens and closes the page's log panel (`window.ocwLog`,
//! `web/ocw-log.js`). The button itself is drawn and hit-tested by the
//! shared touch HUD (`ocw_ui::touch::ConsoleButton`); this is the
//! browser side: the app offers it, keeps `open` in step with the panel
//! (the panel also closes by its own Hide) and carries out a tap.

use bevy::prelude::*;
use ocw_ui::touch::ConsoleButton;

/// What the page's log panel can do.
pub trait PageLog {
    /// There is a page log (`window.ocwLog`).
    fn present(&self) -> bool;
    fn shown(&self) -> bool;
    fn set_shown(&mut self, on: bool);
    /// Where the panel starts (CSS px from the top): below the button row.
    fn reserve(&mut self, px: f32);
}

/// Offers the button, mirrors the panel's state and toggles it on a tap.
///
/// `row_bottom` is the button row's lower edge (CSS px from the top; 0
/// while the row is not drawn): the panel keeps below it, so the button
/// that opened the panel can also close it.
pub fn sync(button: &mut ConsoleButton, log: &mut impl PageLog, row_bottom: f32) {
    button.available = log.present();
    if !button.available {
        button.request = false;
        return;
    }
    log.reserve(row_bottom);
    if std::mem::take(&mut button.request) {
        let on = !log.shown();
        log.set_shown(on);
    }
    button.open = log.shown();
}

#[cfg(target_arch = "wasm32")]
struct JsLog(Option<js_sys::Object>);

#[cfg(target_arch = "wasm32")]
impl JsLog {
    fn new() -> Self {
        let log = web_sys::window()
            .and_then(|w| js_sys::Reflect::get(&w, &"ocwLog".into()).ok())
            .filter(|l| l.is_object())
            .map(js_sys::Object::from);
        Self(log)
    }

    fn call(&self, name: &str) -> Option<wasm_bindgen::JsValue> {
        use wasm_bindgen::JsCast;
        let log = self.0.as_ref()?;
        let f = js_sys::Reflect::get(log, &name.into()).ok()?;
        f.dyn_ref::<js_sys::Function>()?.call0(log).ok()
    }
}

#[cfg(target_arch = "wasm32")]
impl PageLog for JsLog {
    fn present(&self) -> bool {
        self.0.is_some()
    }
    fn shown(&self) -> bool {
        self.call("isShown")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
    }
    fn set_shown(&mut self, on: bool) {
        self.call(if on { "show" } else { "hide" });
    }
    fn reserve(&mut self, px: f32) {
        use wasm_bindgen::JsCast;
        let Some(log) = self.0.as_ref() else { return };
        if let Ok(f) = js_sys::Reflect::get(log, &"reserve".into())
            && let Some(f) = f.dyn_ref::<js_sys::Function>()
        {
            let _ = f.call1(log, &f64::from(px).into());
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn page_console(mut button: ResMut<ConsoleButton>, touch: Res<ocw_ui::touch::RideTouch>) {
    let mut log = JsLog::new();
    let mut next = button.clone();
    let row_bottom = touch
        .buttons_at
        .iter()
        .find(|(b, _)| *b == ocw_render::touch_hud::CornerButton::Console)
        .map_or(0.0, |(_, r)| r.max.y);
    sync(&mut next, &mut log, row_bottom);
    if *button != next {
        *button = next;
    }
}

/// The browser app's console button.
pub struct ConsoleButtonPlugin;

impl Plugin for ConsoleButtonPlugin {
    fn build(&self, app: &mut App) {
        #[cfg(target_arch = "wasm32")]
        app.add_systems(Update, page_console);
        #[cfg(not(target_arch = "wasm32"))]
        let _ = app;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake {
        present: bool,
        shown: bool,
        reserved: f32,
    }
    impl PageLog for Fake {
        fn present(&self) -> bool {
            self.present
        }
        fn shown(&self) -> bool {
            self.shown
        }
        fn set_shown(&mut self, on: bool) {
            self.shown = on;
        }
        fn reserve(&mut self, px: f32) {
            self.reserved = px;
        }
    }

    #[test]
    fn no_page_log_no_button() {
        let mut b = ConsoleButton {
            available: true,
            request: true,
            ..default()
        };
        sync(&mut b, &mut Fake::default(), 0.0);
        assert!(!b.available && !b.request);
    }

    #[test]
    fn a_tap_opens_and_the_next_closes_the_panel() {
        let mut log = Fake {
            present: true,
            ..default()
        };
        let mut b = ConsoleButton::default();
        sync(&mut b, &mut log, 60.0);
        assert!(b.available && !b.open);
        assert_eq!(log.reserved, 60.0, "the panel keeps below the row");
        b.request = true;
        sync(&mut b, &mut log, 60.0);
        assert!(log.shown && b.open && !b.request);
        b.request = true;
        sync(&mut b, &mut log, 60.0);
        assert!(!log.shown && !b.open);
    }

    #[test]
    fn the_panels_own_hide_shows_in_the_button() {
        let mut log = Fake {
            present: true,
            shown: true,
            ..default()
        };
        let mut b = ConsoleButton::default();
        sync(&mut b, &mut log, 60.0);
        assert!(b.open);
        log.shown = false;
        sync(&mut b, &mut log, 60.0);
        assert!(!b.open);
    }
}
