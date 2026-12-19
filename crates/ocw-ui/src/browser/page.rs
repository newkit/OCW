//! What both browser apps read from their page at the start (spec 14
//! Phase 10 B7, 14 Phase 4 4Q *The phone's memory*): the window's first
//! size and the device's facts (`window.ocwDeviceInfo`, written by each
//! app's `index.html`).

/// The window's size at the start: the page's (CSS pixels), never more
/// than Bevy's default; natively Bevy's default. Bevy's default 1280 × 720
/// at an iPhone's pixel ratio of 3 made 3840 × 2160 targets for the first
/// frames (the browser app's 95 MB, v5.42; the workshop app's 4× MSAA
/// ones ~600 MB).
pub fn initial_resolution() -> bevy::window::WindowResolution {
    #[cfg(target_arch = "wasm32")]
    {
        let size = web_sys::window().map(|w| {
            let n = |v: Result<wasm_bindgen::JsValue, _>| {
                v.ok().and_then(|v| v.as_f64()).unwrap_or(0.0)
            };
            (n(w.inner_width()), n(w.inner_height()))
        });
        if let Some((w, h)) = size {
            let (w, h) = start_size(w, h);
            return bevy::window::WindowResolution::new(w, h);
        }
    }
    bevy::window::WindowResolution::default()
}

/// [`initial_resolution`]'s numbers: the page's size in whole pixels, at
/// most 1280 each way (a page without a size: Bevy's default 1280 × 720).
pub fn start_size(w: f64, h: f64) -> (u32, u32) {
    if !(w >= 1.0 && h >= 1.0) {
        return (1280, 720);
    }
    (w.min(1280.0) as u32, h.min(1280.0) as u32)
}

/// The page's facts about the device (`window.ocwDeviceInfo`, JSON);
/// natively nothing known.
pub fn device_info() -> ocw_client::quality::DeviceInfo {
    #[cfg(target_arch = "wasm32")]
    {
        let text = web_sys::window()
            .and_then(|w| js_sys::Reflect::get(&w, &"ocwDeviceInfo".into()).ok())
            .and_then(|v| v.as_string())
            .unwrap_or_default();
        ocw_client::quality::DeviceInfo::from_json(&text)
    }
    #[cfg(not(target_arch = "wasm32"))]
    ocw_client::quality::DeviceInfo::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_window_is_the_pages_size_within_bevys_default() {
        assert_eq!(start_size(430.0, 932.0), (430, 932));
        assert_eq!(start_size(393.0, 659.0), (393, 659));
        assert_eq!(start_size(2560.0, 1440.0), (1280, 1280));
        assert_eq!(start_size(0.0, 0.0), (1280, 720));
        assert_eq!(start_size(f64::NAN, 500.0), (1280, 720));
    }

    #[test]
    fn natively_bevys_default_and_nothing_known() {
        assert_eq!(initial_resolution().physical_width(), 1280);
        assert_eq!(device_info(), ocw_client::quality::DeviceInfo::default());
    }
}
