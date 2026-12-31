//! The console button of the ride's top-left row (spec 14 Phase 10, 10G
//! *The console button*): a third button right of ☰ and the eye that
//! opens and closes the page's log (`window.ocwLog`, `web/ocw-log.js`).
//! The button itself is drawn and hit-tested by the shared touch HUD
//! (`ocw_ui::touch::ConsoleButton`); this is the browser side: the app
//! offers it, keeps `open` in step with the page, carries out a tap and
//! tells the page where the row is ([`LogRow`]) – the log's own buttons
//! are HTML and stand on from the console button in the same line. The
//! page's *Devices* button (HTML too, `index.html`) has the row's next slot
//! while the log is closed ([`LogRow::devices`], `window.ocwDevicesRow`).

use bevy::math::Rect;
use bevy::prelude::*;
use ocw_render::hud::HudBoxes;
use ocw_render::touch_hud::{CORNER_GAP_PX, CORNER_MARGIN_PX, CornerButton};
use ocw_ui::touch::ConsoleButton;

/// The app's button row as the page needs it for the log's buttons (CSS
/// px): the console button's box, where the room beside it ends (the next
/// box of the HUD in the row's way, else the safe area's margin), below
/// what the log's text starts (the row, or the bike computer where it
/// moved below the row), the HUD's scale (the lines' width, the corners'
/// radius, the icons), the side and whether the ride's menu covers it.
/// `devices`: the box of the page's Devices button in the row (left, top,
/// right, bottom; `None`: no such button on this page, or the log's
/// buttons stand there).
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct LogRow {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub limit: f32,
    pub text: f32,
    pub scale: f32,
    pub left_handed: bool,
    pub covered: bool,
    pub devices: Option<[f32; 4]>,
    /// The same for the page's *Where I am* button (`web/ocw-here.js`).
    pub here: Option<[f32; 4]>,
}

impl LogRow {
    /// The row with the console button at `button` in the UI area `ui`
    /// (window px, the safe area) at the HUD scale `scale`.
    pub fn of(button: Rect, ui: Rect, boxes: &HudBoxes, scale: f32, left_handed: bool) -> Self {
        let rect = |[x, y, w, h]: [f32; 4]| Rect::new(x, y, x + w, y + h);
        let mut limit = if left_handed {
            ui.min.x + CORNER_MARGIN_PX
        } else {
            ui.max.x - CORNER_MARGIN_PX
        };
        // (The column's printed lines and the voice status panel, not its
        // whole box: that is as wide as its widest line.)
        let column = boxes.top_right_lines.iter().copied();
        for r in column.chain(boxes.voice_panel).chain(boxes.top_panel) {
            let r = rect(r);
            if r.max.y <= button.min.y || r.min.y >= button.max.y {
                continue;
            }
            if left_handed && r.max.x <= button.min.x {
                limit = limit.max(r.max.x + CORNER_GAP_PX);
            } else if !left_handed && r.min.x >= button.max.x {
                limit = limit.min(r.min.x - CORNER_GAP_PX);
            }
        }
        // The bike computer right below the row stays in sight.
        let text = boxes
            .top_panel
            .map(rect)
            .filter(|p| p.min.y >= button.max.y && p.min.y < button.max.y + button.height())
            .map_or(button.max.y, |p| p.max.y);
        Self {
            left: button.min.x,
            top: button.min.y,
            right: button.max.x,
            bottom: button.max.y,
            limit,
            text,
            scale,
            left_handed,
            covered: false,
            devices: None,
            here: None,
        }
    }

    /// In CSS px, where the window's logical px are not (`s` CSS px each,
    /// [`crate::pointer_scale::css_per_logical`]).
    pub fn scaled(self, s: f32) -> Self {
        Self {
            left: self.left * s,
            top: self.top * s,
            right: self.right * s,
            bottom: self.bottom * s,
            limit: self.limit * s,
            text: self.text * s,
            scale: self.scale * s,
            devices: self.devices.map(|b| b.map(|v| v * s)),
            here: self.here.map(|b| b.map(|v| v * s)),
            ..self
        }
    }
}

/// What the page's log can do.
pub trait PageLog {
    /// There is a page log (`window.ocwLog`).
    fn present(&self) -> bool;
    fn shown(&self) -> bool;
    fn set_shown(&mut self, on: bool);
    /// The page has a Devices button for the row.
    fn devices(&self) -> bool;
    /// The page has a *Where I am* button for the row.
    fn here(&self) -> bool {
        false
    }
    /// Where the button row is now (`None`: not drawn). Called every
    /// frame: the page also learns from it that the app answers.
    fn reserve(&mut self, row: Option<LogRow>);
}

/// Offers the button, mirrors the log's state, toggles it on a tap and
/// tells the page where the row is.
pub fn sync(button: &mut ConsoleButton, log: &mut impl PageLog, row: Option<LogRow>) {
    button.available = log.present();
    button.devices = button.available && log.devices();
    button.here = button.available && log.here();
    if !button.available {
        button.request = false;
        return;
    }
    log.reserve(row);
    if std::mem::take(&mut button.request) {
        let on = !log.shown();
        log.set_shown(on);
    }
    button.open = log.shown();
}

/// The console button's box in `buttons` (window px) as the page's row.
pub fn row_now(
    buttons: &[(CornerButton, Rect)],
    ui: Rect,
    boxes: &HudBoxes,
    scale: f32,
    touch: &ocw_render::touch_hud::TouchHud,
) -> Option<LogRow> {
    let at = |key| buttons.iter().find(|(b, _)| *b == key).map(|(_, r)| *r);
    let r = &at(CornerButton::Console)?;
    let slot = |key| {
        at(key)
            .filter(|_| touch.console != Some(true))
            .map(|d| [d.min.x, d.min.y, d.max.x, d.max.y])
    };
    Some(LogRow {
        covered: touch.menu_open,
        devices: slot(CornerButton::Devices),
        here: slot(CornerButton::Here),
        ..LogRow::of(*r, ui, boxes, scale, touch.left_handed)
    })
}

#[cfg(target_arch = "wasm32")]
struct JsLog<'a> {
    log: Option<js_sys::Object>,
    window: Option<web_sys::Window>,
    /// The row the page was told last.
    told: &'a mut Option<Option<LogRow>>,
}

#[cfg(target_arch = "wasm32")]
impl<'a> JsLog<'a> {
    fn new(told: &'a mut Option<Option<LogRow>>) -> Self {
        let window = web_sys::window();
        let log = window
            .as_ref()
            .and_then(|w| js_sys::Reflect::get(w, &"ocwLog".into()).ok())
            .filter(|l| l.is_object())
            .map(js_sys::Object::from);
        Self { log, window, told }
    }

    /// What takes the row for a button of the page: `ocwDevicesRow`
    /// (`index.html`), `ocwHereRow` (`ocw-here.js`).
    fn row_for(&self, name: &str) -> Option<js_sys::Function> {
        use wasm_bindgen::JsCast;
        let w = self.window.as_ref()?;
        let f = js_sys::Reflect::get(w, &name.into()).ok()?;
        f.dyn_into().ok()
    }

    fn call(&self, name: &str) -> Option<wasm_bindgen::JsValue> {
        use wasm_bindgen::JsCast;
        let log = self.log.as_ref()?;
        let f = js_sys::Reflect::get(log, &name.into()).ok()?;
        f.dyn_ref::<js_sys::Function>()?.call0(log).ok()
    }
}

#[cfg(target_arch = "wasm32")]
impl PageLog for JsLog<'_> {
    fn present(&self) -> bool {
        self.log.is_some()
    }
    fn shown(&self) -> bool {
        self.call("isShown")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
    }
    fn set_shown(&mut self, on: bool) {
        self.call(if on { "show" } else { "hide" });
    }
    fn devices(&self) -> bool {
        self.row_for("ocwDevicesRow").is_some()
    }
    fn here(&self) -> bool {
        self.row_for("ocwHereRow").is_some()
    }
    fn reserve(&mut self, row: Option<LogRow>) {
        use wasm_bindgen::JsCast;
        if *self.told == Some(row) {
            self.call("alive");
            return;
        }
        *self.told = Some(row);
        let json: wasm_bindgen::JsValue = serde_json::to_string(&row)
            .unwrap_or_else(|_| "null".into())
            .into();
        for name in ["ocwDevicesRow", "ocwHereRow"] {
            if let Some(f) = self.row_for(name) {
                let _ = f.call1(&wasm_bindgen::JsValue::NULL, &json);
            }
        }
        let Some(log) = self.log.as_ref() else { return };
        if let Ok(f) = js_sys::Reflect::get(log, &"reserve".into())
            && let Some(f) = f.dyn_ref::<js_sys::Function>()
        {
            let _ = f.call1(log, &json);
        }
    }
}

#[cfg(target_arch = "wasm32")]
#[allow(clippy::too_many_arguments)] // a Bevy system
fn page_console(
    mut button: ResMut<ConsoleButton>,
    touch: Res<ocw_ui::touch::RideTouch>,
    hud: Res<ocw_render::touch_hud::TouchHud>,
    show: Option<Res<ocw_render::hud::ShowHud>>,
    boxes: Option<Res<HudBoxes>>,
    scale: Option<Res<UiScale>>,
    safe: Option<Res<ocw_render::safe_area::SafeArea>>,
    css: Option<Res<crate::pointer_scale::CanvasCss>>,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    mut told: Local<Option<Option<LogRow>>>,
) {
    let window = windows.single().ok();
    let row = window
        // (`hud off` draws no row.)
        .filter(|_| show.is_none_or(|s| s.0))
        .and_then(|w| {
            let (off, size) = ocw_render::safe_area::ui_area(w, safe.as_deref());
            let buttons: Vec<_> = touch
                .buttons_at
                .iter()
                .map(|(b, r)| (*b, Rect::new(r.min.x, r.min.y, r.max.x, r.max.y)))
                .collect();
            row_now(
                &buttons,
                Rect::from_corners(off, off + size),
                boxes.as_deref().unwrap_or(&HudBoxes::default()),
                scale.map_or(1.0, |s| s.0),
                &hud,
            )
        })
        .map(|r| {
            r.scaled(crate::pointer_scale::css_per_logical(
                window,
                css.as_deref().and_then(|c| c.0),
            ))
        });
    let mut next = button.clone();
    sync(&mut next, &mut JsLog::new(&mut told), row);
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
    use ocw_render::touch_hud::{LOG_BUTTONS_MIN_PX, TouchHud, corner_row};

    #[derive(Default)]
    struct Fake {
        present: bool,
        shown: bool,
        devices: bool,
        row: Option<LogRow>,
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
        fn devices(&self) -> bool {
            self.devices
        }
        fn here(&self) -> bool {
            self.devices
        }
        fn reserve(&mut self, row: Option<LogRow>) {
            self.row = row;
        }
    }

    const UI: Rect = Rect {
        min: Vec2::ZERO,
        max: Vec2::new(402.0, 760.0),
    };

    fn row() -> LogRow {
        let button = Rect::new(124.0, 100.0, 172.0, 148.0);
        LogRow::of(button, UI, &HudBoxes::default(), 0.75, false)
    }

    #[test]
    fn no_page_log_no_button() {
        let mut b = ConsoleButton {
            available: true,
            request: true,
            ..default()
        };
        sync(&mut b, &mut Fake::default(), None);
        assert!(!b.available && !b.request);
    }

    #[test]
    fn a_tap_opens_and_the_next_closes_the_log() {
        let mut log = Fake {
            present: true,
            ..default()
        };
        let mut b = ConsoleButton::default();
        sync(&mut b, &mut log, Some(row()));
        assert!(b.available && !b.open);
        assert_eq!(log.row, Some(row()), "the page knows the row");
        b.request = true;
        sync(&mut b, &mut log, Some(row()));
        assert!(log.shown && b.open && !b.request);
        b.request = true;
        sync(&mut b, &mut log, Some(row()));
        assert!(!log.shown && !b.open);
        sync(&mut b, &mut log, None);
        assert_eq!(log.row, None, "no row drawn");
    }

    /// The page's Devices button gets the slot after the console button;
    /// with the log open its buttons stand there, over the ride's menu the
    /// row is covered, and a page without the button (opened from the
    /// account page) reserves nothing.
    #[test]
    fn the_devices_button_has_the_next_slot_until_the_log_opens() {
        let mut b = ConsoleButton::default();
        let mut log = Fake {
            present: true,
            devices: true,
            ..default()
        };
        sync(&mut b, &mut log, None);
        assert!(b.devices && b.here);
        log.devices = false;
        sync(&mut b, &mut log, None);
        assert!(!b.devices);
        log.devices = true;
        log.present = false;
        sync(&mut b, &mut log, None);
        assert!(!b.devices, "no log, no row to stand in");

        for left_handed in [false, true] {
            let at = ocw_render::touch_hud::page_row_with_location(
                UI.size() / 0.75,
                0.75,
                &[],
                left_handed,
                true,
                true,
                true,
            );
            let at: Vec<_> = at
                .into_iter()
                .map(|(b, r)| (b, Rect::from_corners(r.min * 0.75, r.max * 0.75)))
                .collect();
            let mut touch = TouchHud {
                left_handed,
                console: Some(false),
                ..default()
            };
            let row = |touch: &TouchHud, at: &[_]| {
                row_now(at, UI, &HudBoxes::default(), 0.75, touch).unwrap()
            };
            let r = row(&touch, &at);
            let d = r.devices.expect("a slot");
            let gap = if left_handed {
                r.left - d[2]
            } else {
                d[0] - r.right
            };
            assert!((gap - 8.0).abs() < 0.01, "{gap}");
            assert_eq!((d[1], d[3]), (r.top, r.bottom));
            assert!((d[2] - d[0] - 48.0).abs() < 0.01);
            assert_eq!(r.scaled(0.5).devices, Some(d.map(|v| v / 2.0)));
            // *Where I am* is the next again.
            let h = r.here.expect("a slot");
            assert!(((h[0] - d[0]).abs() - 56.0).abs() < 0.01 && h[1] == d[1]);
            touch.console = Some(true);
            let open = row(&touch, &at);
            assert_eq!((open.devices, open.here), (None, None), "the log is open");
            touch.console = Some(false);
            touch.menu_open = true;
            assert!(row(&touch, &at).covered);
            touch.menu_open = false;
            assert_eq!(row(&touch, &at[..3]).devices, None);
        }
    }

    #[test]
    fn a_log_the_page_closed_shows_in_the_button() {
        let mut log = Fake {
            present: true,
            shown: true,
            ..default()
        };
        let mut b = ConsoleButton::default();
        sync(&mut b, &mut log, Some(row()));
        assert!(b.open);
        log.shown = false;
        sync(&mut b, &mut log, Some(row()));
        assert!(!b.open);
    }

    /// Phones from 320 to 430 px wide, upright and sideways, with and
    /// without a notch, both hands, HUD sizes 75 to 150 %: the page gets a
    /// row inside the safe area whose room ends at the margin or before
    /// the next box of the HUD.
    #[test]
    fn the_page_gets_the_room_beside_the_row() {
        for (w, h) in [
            (320.0f32, 568.0f32),
            (360.0, 640.0),
            (375.0, 667.0),
            (390.0, 844.0),
            (402.0, 874.0),
            (430.0, 932.0),
        ] {
            for (size, off) in [
                (Vec2::new(w, h), Vec2::ZERO),
                (Vec2::new(w, h - 93.0), Vec2::new(0.0, 59.0)),
                (Vec2::new(h, w), Vec2::ZERO),
                (Vec2::new(h - 118.0, w - 21.0), Vec2::new(59.0, 0.0)),
            ] {
                for hud in [0.75f32, 1.0, 1.5] {
                    for left_handed in [false, true] {
                        let k = ocw_render::hud_fit::HudLayout::of(size, hud).ui_scale(hud);
                        let ui = Rect::from_corners(off, off + size);
                        let at: Vec<_> = corner_row(size / k, k, &[], left_handed, true)
                            .into_iter()
                            .map(|(b, r)| (b, Rect::from_corners(r.min * k + off, r.max * k + off)))
                            .collect();
                        let touch = TouchHud {
                            left_handed,
                            console: Some(true),
                            ..default()
                        };
                        let case = format!("{size} {hud} left-handed {left_handed}");
                        let r = row_now(&at, ui, &HudBoxes::default(), k, &touch).unwrap();
                        assert!((r.bottom - r.top - 48.0).abs() < 0.01, "{case}: {r:?}");
                        assert!((r.right - r.left - 48.0).abs() < 0.01, "{case}: {r:?}");
                        assert_eq!(r.scale, k, "{case}");
                        let room = if left_handed {
                            assert!((r.limit - ui.min.x - 12.0).abs() < 0.01, "{case}: {r:?}");
                            r.left - r.limit
                        } else {
                            assert!((ui.max.x - r.limit - 12.0).abs() < 0.01, "{case}: {r:?}");
                            r.limit - r.right
                        };
                        // Always room for three buttons of 36 px, from
                        // 390 px on for all five.
                        assert!(room >= 8.0 + 3.0 * 36.0 + 2.0 * 4.0, "{case}: {room}");
                        if size.x >= 390.0 {
                            assert!(room >= LOG_BUTTONS_MIN_PX, "{case}: {room}");
                        }
                        // A box of the HUD further along the row ends the
                        // room before it, one above or below does not.
                        let x = if left_handed {
                            r.left - 110.0
                        } else {
                            r.right + 90.0
                        };
                        for (y, near) in [(r.top + 10.0, true), (r.bottom, false)] {
                            let boxes = HudBoxes {
                                top_right_lines: vec![[x, y, 20.0, 15.0]],
                                ..default()
                            };
                            let l = row_now(&at, ui, &boxes, k, &touch).unwrap().limit;
                            let want = match (near, left_handed) {
                                (false, _) => r.limit,
                                (true, false) => r.limit.min(x - 8.0),
                                (true, true) => r.limit.max(x + 28.0),
                            };
                            assert_eq!(l, want, "{case}");
                        }
                    }
                }
            }
        }
    }

    /// The text starts below the row, and below the bike computer where
    /// that moved below the row; the open menu covers the row; a canvas
    /// whose logical px are not the page's is converted.
    #[test]
    fn the_text_starts_below_the_row_and_the_bike_computer() {
        assert_eq!(row().text, 148.0);
        let button = Rect::new(124.0, 12.0, 172.0, 60.0);
        let boxes = HudBoxes {
            top_panel: Some([190.0, 65.0, 370.0, 58.0]),
            ..default()
        };
        let r = LogRow::of(button, UI, &boxes, 0.75, false);
        assert_eq!((r.text, r.limit), (123.0, 390.0));
        let touch = TouchHud {
            menu_open: true,
            ..default()
        };
        let at = [(CornerButton::Console, button)];
        let r = row_now(&at, UI, &HudBoxes::default(), 0.75, &touch).unwrap();
        assert!(r.covered);
        assert!(row_now(&[], UI, &HudBoxes::default(), 0.75, &touch).is_none());
        let half = r.scaled(0.5);
        assert_eq!((half.left, half.bottom, half.scale), (62.0, 30.0, 0.375));
        let json = serde_json::to_string(&Some(r)).unwrap();
        assert!(
            json.contains("\"left\":124.0") && json.contains("\"covered\":true"),
            "{json}"
        );
    }
}
