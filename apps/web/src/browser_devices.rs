//! The page's device flow (spec §14 Phase 10 B4; wasm32 only, kept thin):
//! the overlay's buttons call [`page_connect`] in their click handler, so
//! the browser's chooser opens within the user gesture Web Bluetooth
//! needs; the chosen device becomes a `WebBluetoothBackend` (the shared
//! `ocw-devices` protocol on the page's event loop), which the Bevy glue
//! (`crate::plugin`) hands to the session. The devices of this origin are
//! remembered in `localStorage`; with permission persistence
//! (`navigator.bluetooth.getDevices()`) they reconnect after a reload
//! without the chooser.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, Weak};

use bevy::prelude::*;
use ocw_devices::DeviceBackend;
use ocw_devices::ble::runner::TrainerAccess;
use ocw_devices::ble::web::{self, BluetoothDevice, DeviceKind, Remembered, WebBluetoothBackend};
use wasm_bindgen::JsValue;
use wasm_bindgen::prelude::wasm_bindgen;

use crate::devices::{Bluetooth, WebDevices};

// Keep JS objects on the page thread until the session actually needs
// them. A manual selection wins a race with the list of remembered IDs.
struct Pick {
    device: BluetoothDevice,
    kind: DeviceKind,
    manual: bool,
}

#[derive(Default)]
struct Page {
    pending: Vec<Pick>,
    messages: Vec<String>,
    notice: Option<String>,
    bluetooth: Option<Bluetooth>,
    refresh: u32,
    restored: bool,
    next: u32,
    requests: BTreeMap<DeviceKind, u32>,
    cancelled_hr: bool,
    grants: Option<Vec<String>>,
    paused: bool,
    controls: Vec<Weak<TrainerAccess>>,
}

thread_local! {
    static PAGE: RefCell<Page> = RefCell::default();
}

/// The devices as JSON for the overlay (`window.ocw.devices()`).
static JSON: Mutex<String> = Mutex::new(String::new());

fn guarded() -> bool {
    // Set by the shell before starting Wasm, using its WebKit detection.
    // Unknown shells get the same conservative default.
    js_sys::Reflect::get(&js_sys::global(), &"ocwWebKit".into())
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(true)
}

fn hidden() -> bool {
    web_sys::window()
        .and_then(|w| w.document())
        .is_none_or(|d| d.hidden())
}

pub fn bluetooth() -> Bluetooth {
    PAGE.with_borrow(|p| p.bluetooth.unwrap_or(Bluetooth::Unknown))
}

/// Hand the chosen devices to the ride once. Repeating a grant in
/// getDevices or choosing a live device must not start a second listener;
/// a new choice replaces an unguarded device that is not connected or was
/// connected as something else ([`WebDevices::keeps_connection`]).
pub fn hand_over(devices: &mut WebDevices) -> Vec<String> {
    let (mut picks, mut lines, paused) = PAGE.with_borrow_mut(|p| {
        if let Some(grants) = p.grants.take() {
            devices.retain_browser_devices(&grants);
        }
        if std::mem::take(&mut p.cancelled_hr) {
            devices.pair_next_strap = false;
        }
        (
            std::mem::take(&mut p.pending),
            std::mem::take(&mut p.messages),
            std::mem::take(&mut p.paused),
        )
    });
    if paused {
        devices.clear_browser_readings();
    }
    picks.sort_by_key(|pick| !pick.manual);
    for pick in picks {
        let id = pick.device.id();
        let kind = pick.kind;
        if !pick.manual
            && (devices.remembered.kind_of(&id) != Some(kind)
                || (!devices.hr.reconnect && devices.hr.id.as_ref() == Some(&id)))
        {
            continue;
        }
        if pick.manual {
            devices.select_browser_device(&id, kind);
        }
        if devices.keeps_connection(&id, kind, pick.manual) {
            if pick.manual
                && kind == DeviceKind::HeartRate
                && std::mem::take(&mut devices.pair_next_strap)
            {
                lines.push(devices.pair_hr(&id).unwrap_or_else(|e| e));
            }
            continue;
        }
        let visible = !hidden();
        let mut backend = WebBluetoothBackend::new(pick.device);
        let access = guarded().then(|| {
            let a = Arc::new(TrainerAccess::new(kind == DeviceKind::Trainer));
            a.foreground(visible);
            PAGE.with_borrow_mut(|p| {
                p.controls.retain(|c| c.strong_count() > 0);
                p.controls.push(Arc::downgrade(&a));
            });
            a
        });
        if let Some(a) = &access {
            backend = backend.with_access(a.clone());
        }
        match backend.start() {
            Ok(handle) => lines.push(devices.add_with_access(handle, kind, id, access)),
            Err(e) => lines.push(format!("Could not connect {}. {e}", kind.label())),
        }
    }
    lines
}

pub fn publish(json: String) {
    *JSON.lock().expect("not poisoned") = json;
}

fn storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok()?
}

/// The remembered devices of this origin (`localStorage`).
pub fn load_remembered() -> Remembered {
    storage()
        .and_then(|s| s.get_item(Remembered::STORAGE_KEY).ok().flatten())
        .map(|t| Remembered::parse(&t))
        .unwrap_or_default()
}

/// The paired heart-rate sensor of this origin (spec 3.4.2; `ocw.hr`).
pub fn load_hr() -> ocw_client::menu::heart_rate::HrPairing {
    use ocw_client::menu::heart_rate::HrPairing;
    storage()
        .and_then(|s| s.get_item(HrPairing::STORAGE_KEY).ok().flatten())
        .map(|t| HrPairing::parse(&t))
        .unwrap_or_default()
}

pub fn save_hr(p: &ocw_client::menu::heart_rate::HrPairing) {
    use ocw_client::menu::heart_rate::HrPairing;
    if let Some(s) = storage() {
        let _ = s.set_item(HrPairing::STORAGE_KEY, &p.to_text());
    }
}

pub fn save_remembered(r: &Remembered) {
    if let Some(s) = storage() {
        let _ = s.set_item(Remembered::STORAGE_KEY, &r.to_text());
    }
}

pub fn start() {
    refresh(!hidden());
}

/// Refresh on foreground return, panel open and changes to the chooser.
/// An advisory adapter probe cannot block pairing or remembered devices.
#[wasm_bindgen(js_name = refreshBluetooth)]
pub fn refresh(visible: bool) {
    let present = web::has_web_bluetooth();
    let (generation, restore, before_chooser) = PAGE.with_borrow_mut(|p| {
        p.refresh = p.refresh.wrapping_add(1);
        p.paused |= !visible || !present;
        for a in p.controls.iter().filter_map(Weak::upgrade) {
            a.foreground(visible && present);
        }
        if !present {
            p.bluetooth = Some(Bluetooth::Missing);
            p.requests.clear();
            p.cancelled_hr = true;
            p.grants = Some(Vec::new());
            p.restored = false;
            p.pending.clear();
        } else if !visible && guarded() {
            // Permissions can change while away. Preserve direct picks
            // but discard old automatic results before checking again.
            p.restored = false;
            p.pending.retain(|pick| pick.manual);
        } else if visible {
            p.bluetooth = Some(Bluetooth::Available);
        }
        (p.refresh, !p.restored, p.next)
    });
    if !present || !visible {
        return;
    }
    wasm_bindgen_futures::spawn_local(async move {
        let available = web::availability().await;
        PAGE.with_borrow_mut(|p| {
            if p.refresh == generation && available == Some(false) {
                p.bluetooth = Some(Bluetooth::NoAdapter);
            }
        });
    });
    if restore {
        wasm_bindgen_futures::spawn_local(async move {
            let permitted = web::permitted_device_list().await;
            if !PAGE.with_borrow_mut(|p| {
                if p.refresh != generation {
                    return false;
                }
                p.restored = true;
                if guarded()
                    && p.next == before_chooser
                    && p.requests.is_empty()
                    && let Some(list) = &permitted
                {
                    p.grants = Some(list.iter().map(BluetoothDevice::id).collect());
                }
                true
            }) {
                return;
            }
            let remembered = load_remembered();
            let hr = load_hr();
            for device in permitted.unwrap_or_default() {
                let id = device.id();
                let Some(kind) = remembered.kind_of(&id) else {
                    continue;
                };
                if !hr.reconnect && hr.id.as_ref() == Some(&id) {
                    continue;
                }
                PAGE.with_borrow_mut(|p| {
                    if p.refresh == generation {
                        p.pending.push(Pick {
                            device,
                            kind,
                            manual: false,
                        });
                    }
                });
            }
        });
    }
}

/// Opens the chooser synchronously in the click or key event. Do not
/// consult the cached state or wait for availability first.
pub fn connect(kind: DeviceKind) -> Result<String, String> {
    if !web::has_web_bluetooth() {
        refresh(!hidden());
        return Err(crate::devices::NO_WEB_BLUETOOTH.into());
    }
    let chosen = web::request(kind)?;
    let ticket = PAGE.with_borrow_mut(|p| {
        p.bluetooth = Some(Bluetooth::Available);
        p.next = p.next.wrapping_add(1);
        p.requests.insert(kind, p.next);
        p.notice = None;
        p.next
    });
    wasm_bindgen_futures::spawn_local(async move {
        let result = chosen.await;
        PAGE.with_borrow_mut(|p| {
            if p.requests.get(&kind) != Some(&ticket) {
                return;
            }
            p.requests.remove(&kind);
            match result {
                Ok(device) => p.pending.push(Pick {
                    device,
                    kind,
                    manual: true,
                }),
                Err(e) => {
                    p.cancelled_hr |= kind == DeviceKind::HeartRate;
                    p.notice = Some(e.clone());
                    p.messages
                        .push(format!("No {} connected. {e}", kind.label()));
                }
            }
        });
    });
    Ok(format!(
        "Choose your {} in the browser's list …",
        kind.label()
    ))
}

#[wasm_bindgen(js_name = bluetoothNotice)]
pub fn notice() -> Option<String> {
    PAGE.with_borrow_mut(|p| p.notice.take())
}

/// Only the live connection with this token can opt in. Revoke any
/// previous controller before arming another trainer.
#[wasm_bindgen(js_name = trainerControl)]
pub fn trainer_control(token: u32, allow: bool) -> bool {
    if allow && (hidden() || !web::has_web_bluetooth() || !user_gesture()) {
        return false;
    }
    PAGE.with_borrow(|p| {
        let live = || p.controls.iter().filter_map(Weak::upgrade);
        let Some(selected) = live().find(|a| a.status().is_some_and(|s| s.token == token)) else {
            return false;
        };
        if allow {
            for other in live().filter(|a| !Arc::ptr_eq(a, &selected)) {
                other.revoke();
            }
        }
        selected.set_allowed(token, allow)
    })
}

fn user_gesture() -> bool {
    let active = || {
        let nav = web_sys::window()?.navigator();
        let activation = js_sys::Reflect::get(&nav, &"userActivation".into()).ok()?;
        js_sys::Reflect::get(&activation, &"isActive".into())
            .ok()?
            .as_bool()
    };
    active() == Some(true)
}

/// `window.ocw.connectDevice(kind)`: the overlay's buttons (in their click
/// handler).
#[wasm_bindgen(js_name = connectDevice)]
pub fn page_connect(kind: &str) -> Result<String, JsValue> {
    let kind = DeviceKind::parse(kind)
        .ok_or_else(|| JsValue::from_str(&format!("unknown device kind {kind}")))?;
    connect(kind).map_err(|e| JsValue::from_str(&e))
}

/// `window.ocw.devices()`: the devices, the trainer and Web Bluetooth's
/// state as JSON (the overlay and the browser test read it).
#[wasm_bindgen(js_name = devices)]
pub fn page_devices() -> String {
    JSON.lock().expect("not poisoned").clone()
}
