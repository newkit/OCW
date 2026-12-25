//! Unicorn mode in the browser (spec §14 Phase 13 G5, v3.37): the
//! desktop's god mode, shared as `ocw_ui::god` (keys by what they type –
//! the `KeyboardEvent.key` –, gamepad, mouse, touch on the left half,
//! inspection and pins, the HUD, the menu row and settings, the console
//! commands with their permissions; the server's rules in a shared ride
//! over WebTransport), plus what only the page has:
//!
//! - **Pointer Lock:** Bevy asks for it on the canvas when the flight
//!   captures the pointer (G, the menu row or a click are the user gesture
//!   the browser wants); the browser ends it itself on Esc and may refuse
//!   it, so [`ocw_ui::god::PointerLockWatch`] frees the captured pointer
//!   when `document.pointerLockElement` is gone – the next Esc opens the
//!   menu, a click locks again;
//! - **what a wheel event comes from:** browsers send a mouse wheel, a
//!   touchpad's two fingers and its pinch as the same event in pixels; the
//!   page's `WheelEvent` tells them apart ([`browser_note`]);
//! - **`window.ocw.god()`:** the flight as JSON for the page and the
//!   headless test ([`god_json`]).

use std::sync::Mutex;

use bevy::prelude::*;
use ocw_ui::god::touchpad::{WheelNote, browser_note};
use ocw_ui::god::{FlightPointer, GodStatus, PointerLockWatch, WheelSource};

pub struct WebGodPlugin;

impl Plugin for WebGodPlugin {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<ocw_ui::god::GodPlugin>() {
            app.add_plugins(ocw_ui::god::GodPlugin);
        }
        #[cfg(target_arch = "wasm32")]
        app.add_systems(Startup, listen_to_wheel);
        app.add_systems(PreUpdate, (watch_pointer_lock, note_wheel))
            .add_systems(Last, publish);
    }
}

/// Whether the page holds the Pointer Lock (natively: whatever the app
/// asked for, so the tests see the desktop's behaviour).
fn page_locked(captured: bool) -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = captured;
        crate::browser::pointer_locked()
    }
    #[cfg(not(target_arch = "wasm32"))]
    captured
}

/// Frees the captured pointer when the browser ended or refused the lock.
fn watch_pointer_lock(
    time: Res<Time>,
    pointer: Option<ResMut<FlightPointer>>,
    mut watch: Local<PointerLockWatch>,
) {
    let Some(mut pointer) = pointer else { return };
    let locked = page_locked(pointer.captured);
    let keep = watch.keep(pointer.captured, locked, time.elapsed_secs_f64());
    if pointer.captured && !keep {
        info!("unicorn mode: the browser released the pointer lock");
        pointer.captured = false;
    }
}

/// The page's latest wheel event ([`note_wheel_event`]).
static WHEEL: Mutex<Option<WheelNote>> = Mutex::new(None);

/// Notes a `WheelEvent` of the page: its fields as [`browser_note`] reads
/// them.
pub fn note_wheel_event(delta: [f64; 2], wheel_delta: [f64; 2], pixels: bool, ctrl: bool) {
    *WHEEL.lock().expect("not poisoned") = Some(browser_note(delta, wheel_delta, pixels, ctrl));
}

/// Hears every wheel event before the canvas does (the capture phase), so
/// the note is there when winit's event is read.
#[cfg(target_arch = "wasm32")]
fn listen_to_wheel() {
    use wasm_bindgen::prelude::*;
    let number = |e: &web_sys::Event, name: &str| {
        js_sys::Reflect::get(e, &name.into())
            .ok()
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0)
    };
    let heard = Closure::<dyn FnMut(web_sys::Event)>::new(move |e: web_sys::Event| {
        // The deltas first: Firefox then gives them in pixels, as to winit.
        let delta = [number(&e, "deltaX"), number(&e, "deltaY")];
        let wheel = [number(&e, "wheelDeltaX"), number(&e, "wheelDeltaY")];
        let ctrl = js_sys::Reflect::get(&e, &"ctrlKey".into()).is_ok_and(|v| v.is_truthy());
        note_wheel_event(delta, wheel, number(&e, "deltaMode") == 0.0, ctrl);
    });
    if let Some(w) = web_sys::window() {
        let _ = w.add_event_listener_with_callback_and_bool(
            "wheel",
            heard.as_ref().unchecked_ref(),
            true,
        );
    }
    // For the page's life.
    heard.forget();
}

/// Hands the note to the flight ([`WheelSource`]).
fn note_wheel(source: Option<ResMut<WheelSource>>) {
    if let Some(mut s) = source {
        s.set_if_neq(WheelSource(*WHEEL.lock().expect("not poisoned")));
    }
}

/// The flight as JSON for the page (`window.ocw.god()`).
static GOD_JSON: Mutex<String> = Mutex::new(String::new());

/// The last published flight state (JSON; empty before the first frame).
pub fn god_json() -> String {
    GOD_JSON.lock().expect("not poisoned").clone()
}

/// The flight's JSON: the phase, the pointer, the unicorn's position and
/// height, the view's direction (rad) and speed scale, the inspection's
/// panel, the pins.
pub fn flight_json(
    status: &GodStatus,
    pointer: &FlightPointer,
    view: &ocw_render::RideView,
) -> String {
    let f = view.flight.as_ref();
    serde_json::json!({
        "active": status.active,
        "flying": status.flying,
        "asking": status.asking,
        "captured": pointer.captured,
        "pos": f.map(|f| f.pos),
        "height_m": f.map(|f| f.height_m),
        "yaw": f.map(|f| f.yaw),
        "pitch": f.map(|f| f.pitch),
        "speed_mps": f.map(|f| f.speed_mps),
        "scale": f.map(|f| f.scale),
        "first_person": f.map(|f| f.first_person),
        "panel": f.map(|f| f.panel.clone()).unwrap_or_default(),
        "pins": view.pins.len(),
        "unicorns": view.unicorns.len(),
    })
    .to_string()
}

fn publish(
    status: Option<Res<GodStatus>>,
    pointer: Option<Res<FlightPointer>>,
    view: Option<Res<ocw_render::RideView>>,
) {
    let (Some(status), Some(pointer), Some(view)) = (status, pointer, view) else {
        return;
    };
    *GOD_JSON.lock().expect("not poisoned") = flight_json(&status, &pointer, &view);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_flight_json_names_the_phase_height_and_inspection() {
        let mut view = ocw_render::RideView::new(ocw_world::Route::test_loop());
        let riding = flight_json(&GodStatus::default(), &FlightPointer::default(), &view);
        let v: serde_json::Value = serde_json::from_str(&riding).unwrap();
        assert_eq!(v["flying"], false);
        assert!(v["pos"].is_null() && v["yaw"].is_null());
        view.flight = Some(ocw_render::FlightView {
            pos: [10.0, 520.0, -30.0],
            height_m: 80.0,
            panel: vec!["Position x 10 z -30 m".into()],
            yaw: 0.5,
            pitch: -0.25,
            ..Default::default()
        });
        let flying = flight_json(
            &GodStatus {
                active: true,
                flying: true,
                asking: false,
            },
            &FlightPointer { captured: true },
            &view,
        );
        let v: serde_json::Value = serde_json::from_str(&flying).unwrap();
        assert_eq!(v["flying"], true);
        assert_eq!(v["captured"], true);
        assert_eq!(v["pos"][1], 520.0);
        assert_eq!(v["height_m"], 80.0);
        assert_eq!(v["panel"][0], "Position x 10 z -30 m");
        assert_eq!(
            (v["yaw"].as_f64(), v["pitch"].as_f64()),
            (Some(0.5), Some(-0.25))
        );
    }
}
