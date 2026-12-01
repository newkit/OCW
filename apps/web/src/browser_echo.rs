//! The echo test page's microphone and playback in the browser (spec
//! 7.1.14; wasm32 only, kept thin – the page is shared,
//! `ocw_ui::echo_test`): calls on `window.ocwVoice` (`web/ocw-voice.js`):
//! `echoStart(input, output)` asks for the microphone (only now, when the
//! page opens), `echoTake()` hands over its samples since the last frame,
//! `echoInfo()` the device, rate and state, `echoPlay` / `echoStopPlay`
//! the recording's playback.

use js_sys::{Float32Array, Function, Reflect};
use ocw_ui::echo_test::{EchoCapture, EchoTestHost};
use wasm_bindgen::{JsCast, JsValue};

fn call(name: &str, args: &[JsValue]) -> Option<JsValue> {
    let w = web_sys::window()?;
    let shim = Reflect::get(&w, &JsValue::from_str("ocwVoice"))
        .ok()
        .filter(|v| v.is_object())?;
    let f: Function = Reflect::get(&shim, &JsValue::from_str(name))
        .ok()?
        .dyn_into()
        .ok()?;
    let a = js_sys::Array::new();
    for v in args {
        a.push(v);
    }
    f.apply(&shim, &a).ok()
}

fn opt(s: Option<String>) -> JsValue {
    s.map_or(JsValue::NULL, |s| JsValue::from_str(&s))
}

/// The page's samples since the last call (`Float32Array`).
pub fn floats(v: Option<JsValue>) -> Vec<f32> {
    v.and_then(|v| v.dyn_into::<Float32Array>().ok())
        .map(|a| a.to_vec())
        .unwrap_or_default()
}

pub fn host() -> EchoTestHost {
    EchoTestHost {
        start: |_, input, output| {
            call("echoStart", &[opt(input), opt(output)]);
        },
        stop: |_| {
            call("echoStop", &[]);
        },
        take: |_| {
            if call("echoInfo", &[]).is_none() {
                return EchoCapture {
                    error: Some("the page has no voice shim (ocw-voice.js)".into()),
                    ..Default::default()
                };
            }
            let samples = floats(call("echoTake", &[]));
            let info: serde_json::Value = call("echoInfo", &[])
                .and_then(|v| v.as_string())
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_default();
            let text = |k: &str| info[k].as_str().map(str::to_owned);
            EchoCapture {
                samples,
                rate: info["rate"].as_f64().unwrap_or(0.0) as u32,
                input: text("input").unwrap_or_default(),
                output: text("output").unwrap_or_default(),
                error: text("error"),
                hint: text("hint"),
            }
        },
        play: |_, clip, volume| {
            let a = Float32Array::from(clip.samples.as_slice());
            call(
                "echoPlay",
                &[a.into(), JsValue::from(clip.rate), JsValue::from(volume)],
            );
        },
        stop_play: |_| {
            call("echoStopPlay", &[]);
        },
    }
}
